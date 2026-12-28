use super::tests::{Dirs, FLOW, GLOBAL, GLOBAL_FLOW, LISTED, PROJECT, dirs};
use super::*;

const NEW: &str = "project/.sakusen/workflows/new.yml";
const GLOBAL_NEW: &str = "home/.sakusen/workflows/new.yml";
const ONE: &str = "steps:\n  - name: go\n    prompt: |-\n      do it\n";

fn blank() -> Body {
    Body::Blank { step: "go".to_owned(), agent: None, prompt: "do it\n".to_owned() }
}

fn planned(d: &Dirs, from: &str, tier: Tier, name: &str, body: Body) -> Result<Planned, SaveError> {
    let creation = Creation::start(&d.env, &d.at("project"), from).unwrap();
    creation.plan(&d.env, &NewWorkflow { tier, name: name.to_owned(), body })
}

fn visible(cfg: &Config) -> Vec<String> {
    cfg.workflows.iter().filter(|w| !w.hidden).map(|w| w.name.clone()).collect()
}

/// Creates a workflow, checks that one undo takes it back, and returns the
/// notices.
#[track_caller]
fn create(d: &Dirs, from: &str, tier: Tier, name: &str, body: Body) -> Vec<String> {
    let before = d.files();
    let plan = planned(d, from, tier, name, body).unwrap_or_else(|e| panic!("{e}"));
    let notices = plan.notices().to_vec();
    let undo = plan.save(&d.env).unwrap();
    let after = d.files();
    undo.revert().unwrap();
    assert_eq!(d.files(), before);
    after.into_iter().for_each(|(path, text)| std::fs::write(path, text).unwrap());
    assert!(visible(&d.load()).iter().any(|n| n == name));
    notices
}

#[track_caller]
fn refused(d: &Dirs, from: &str, tier: Tier, name: &str, body: Body) -> String {
    let before = d.files();
    let e = planned(d, from, tier, name, body).unwrap_err();
    assert_eq!(d.files(), before);
    e.to_string()
}

fn flow(name: &str) -> String {
    format!("  - {{name: {name}, steps: [{{name: a, prompt: x}}]}}\n")
}

#[test]
fn a_new_workflow_joins_every_shape_of_list() {
    let f = flow("old");
    for (config, want) in [
        (format!("workflows:\n{f}# end\n"), format!("workflows:\n{f}  - new\n# end\n")),
        (format!("workflows:\n\n{f}\non_complete: none"), format!("workflows:\n\n{f}  - new\n\non_complete: none")),
        (
            "workflows: [{name: old, steps: [{name: a, prompt: x}]}] # c\n".to_owned(),
            "workflows: [{name: old, steps: [{name: a, prompt: x}]}, new] # c\n".to_owned(),
        ),
        (format!("workflows:\r\n{}", f.replace('\n', "\r\n")), format!("workflows:\r\n{}  - new\r\n", f.replace('\n', "\r\n"))),
    ] {
        let d = dirs(&[(PROJECT, &config)]);
        assert_eq!(create(&d, "old", Tier::Project, "new", blank()), [""; 0], "{config}");
        assert_eq!(d.read(PROJECT), want);
        assert_eq!(d.read(NEW), ONE);
        assert_eq!(visible(&d.load()), ["old", "new"]);
    }
}

#[test]
fn a_first_workflow_replaces_the_built_in_one() {
    let notice = [messages::new_replaces_builtin(messages::NEW_SCOPE_PROJECT, "new")];
    for (config, want) in [
        ("", "workflows:\n  - new\n"),
        ("# only\n", "# only\nworkflows:\n  - new\n"),
        ("# only", "# only\nworkflows:\n  - new\n"),
        ("on_complete: none\n", "on_complete: none\nworkflows:\n  - new\n"),
        ("workflows:\non_complete: none\n", "workflows:\n  - new\non_complete: none\n"),
        ("workflows: []\n", "workflows:\n  - new\n"),
        ("{}\n", "{workflows: [new]}\n"),
    ] {
        let d = dirs(&[(PROJECT, config)]);
        assert_eq!(create(&d, "default", Tier::Project, "new", blank()), notice, "{config}");
        assert_eq!(d.read(PROJECT), want);
    }
}

#[test]
fn a_projects_first_list_keeps_the_global_workflows() {
    let global = format!("workflows:\n{}{}", flow("g1"), flow("g2"));
    let d = dirs(&[(GLOBAL, &global), ("home/.sakusen/workflows/extra.yml", ONE), (PROJECT, "on_complete: none\n")]);
    let notices = create(&d, "g1", Tier::Project, "new", blank());
    let names = ["g1".to_owned(), "g2".to_owned()];
    assert_eq!(notices, [messages::new_lists_global(&names), messages::new_drops_hidden(&["extra".to_owned()])]);
    assert_eq!(d.read(PROJECT), "on_complete: none\nworkflows:\n  - g1\n  - g2\n  - new\n");
    let cfg = d.load();
    assert_eq!(visible(&cfg), ["g1", "g2", "new"]);
    assert_eq!(cfg.workflow("").unwrap().name, "g1");
}

#[test]
fn files_without_a_list_stay_hidden_and_the_default_is_told() {
    let d = dirs(&[(PROJECT, ""), (FLOW, ONE)]);
    let notices = create(&d, "flow", Tier::Project, "new", blank());
    assert_eq!(notices, [messages::new_default_changes(messages::NEW_SCOPE_PROJECT, None, "new")]);
    assert_eq!(visible(&d.load()), ["new"]);
    assert!(d.load().workflow("flow").is_some());
}

#[test]
fn a_global_workflow_is_listed_where_the_project_lists_its_own() {
    let d = dirs(&[(GLOBAL, &format!("workflows:\n{}", flow("g"))), LISTED, (FLOW, ONE)]);
    let plan = planned(&d, "flow", Tier::Global, "new", blank()).unwrap();
    assert_eq!(plan.files().collect::<Vec<_>>(), [d.at(GLOBAL_NEW), d.at(GLOBAL), d.at(PROJECT)]);
    assert_eq!((plan.tier(), plan.name()), (Tier::Global, "new"));
    assert_eq!(create(&d, "flow", Tier::Global, "new", blank()), [""; 0]);
    assert_eq!(d.read(PROJECT), "workflows: [flow, new]\n");
    assert_eq!(d.read(GLOBAL), format!("workflows:\n{}  - new\n", flow("g")));

    // Without its own list the project sees the global one.
    let d = dirs(&[(GLOBAL, ""), (PROJECT, "")]);
    let notices = create(&d, "default", Tier::Global, "new", blank());
    assert_eq!(notices, [messages::new_replaces_builtin(messages::NEW_SCOPE_GLOBAL, "new")]);
    assert_eq!((d.read(GLOBAL).as_str(), d.read(PROJECT).as_str()), ("workflows:\n  - new\n", ""));
}

#[test]
fn a_blank_step_takes_an_agent() {
    let d = dirs(&[(PROJECT, "agents: {fast: {command: run}}\n")]);
    let body = |agent: &str, step: &str, prompt: &str| Body::Blank {
        step: step.to_owned(),
        agent: Some(agent.to_owned()),
        prompt: prompt.to_owned(),
    };
    create(&d, "default", Tier::Project, "new", body("fast", "go", "x"));
    assert!(d.read(NEW).contains("    agent: fast\n"));
    assert!(refused(&d, "new", Tier::Project, "n2", body("nope", "go", "x")).contains("nope"));
    assert_eq!(refused(&d, "new", Tier::Project, "n2", body("fast", "", "x")), messages::EDIT_NAME_EMPTY);
    assert_eq!(refused(&d, "new", Tier::Project, "n2", body("fast", "go", "\n")), messages::EDIT_EMPTY);
}

#[test]
fn names_that_cannot_be_used_are_refused() {
    let d = dirs(&[(GLOBAL, &format!("workflows:\n{}", flow("g"))), LISTED, (FLOW, ONE)]);
    for (tier, name, why) in [
        (Tier::Project, "", messages::EDIT_NAME_EMPTY.to_owned()),
        (Tier::Project, "My Flow", messages::NEW_NOT_KEBAB.to_owned()),
        (Tier::Project, "flow", messages::new_name_taken("flow")),
        (Tier::Project, "g", messages::new_name_taken("g")),
        (Tier::Global, "flow", messages::new_name_taken("flow")),
    ] {
        assert_eq!(refused(&d, "flow", tier, name, blank()), why, "{name}");
    }
    let d = dirs(&[(GLOBAL, ""), (PROJECT, "")]);
    for tier in [Tier::Project, Tier::Global] {
        assert_eq!(refused(&d, "default", tier, "default", blank()), messages::NEW_BUILTIN_NAME);
    }
    let link = d.at("project/.sakusen/workflows");
    std::fs::create_dir_all(&link).unwrap();
    d.write("project/.sakusen/workflows/used.yaml", ONE);
    assert_eq!(refused(&d, "default", Tier::Project, "used", blank()), messages::new_name_taken("used"));
}

#[test]
fn a_tier_without_its_file_is_refused() {
    let d = dirs(&[(PROJECT, "")]);
    let creation = Creation::start(&d.env, &d.at("project"), "default").unwrap();
    assert_eq!(creation.tier(Tier::Project), Ok(()));
    assert_eq!(creation.tier(Tier::Global), Err(messages::NEW_NO_GLOBAL_FILE));
    assert_eq!(creation.overlays(), Err(messages::NEW_NO_OVERLAY));
    assert_eq!(refused(&d, "default", Tier::Global, "new", blank()), messages::NEW_NO_GLOBAL_FILE);
    let d = dirs(&[(GLOBAL, "")]);
    assert_eq!(refused(&d, "default", Tier::Project, "new", blank()), messages::EDIT_NO_PROJECT_FILE);
    create(&d, "default", Tier::Global, "new", blank());
}

#[test]
fn an_overlay_starts_empty_and_keeps_its_place() {
    let global = format!("workflows:\n{}  - flow\n", flow("g1"));
    let files = [(GLOBAL, global.as_str()), (GLOBAL_FLOW, ONE), ("home/.sakusen/workflows/extra.yml", ONE)];
    // Already listed: only the file is new.
    let d = dirs(&[files[0], files[1], files[2], (PROJECT, "workflows: [flow, g1]\n")]);
    let creation = Creation::start(&d.env, &d.at("project"), "flow").unwrap();
    assert_eq!(creation.overlays().unwrap(), ["g1", "flow", "extra"]);
    assert_eq!(create(&d, "flow", Tier::Project, "flow", Body::Overlay), [""; 0]);
    assert_eq!((d.read(FLOW).as_str(), d.read(PROJECT).as_str()), ("overlay: {}\n", "workflows: [flow, g1]\n"));
    assert!(refused(&d, "flow", Tier::Project, "flow", Body::Overlay).contains("already exists"));
    // No list yet: the name keeps its place in the one that is written.
    let d = dirs(&[files[0], files[1], files[2], (PROJECT, "")]);
    let notices = create(&d, "g1", Tier::Project, "flow", Body::Overlay);
    let listed = ["g1".to_owned(), "flow".to_owned()];
    assert_eq!(notices, [messages::new_lists_global(&listed), messages::new_drops_hidden(&["extra".to_owned()])]);
    assert_eq!(d.read(PROJECT), "workflows:\n  - g1\n  - flow\n");
    // A hidden global workflow is listed at the end.
    let d = dirs(&[files[0], files[1], files[2], (PROJECT, "workflows: [g1]\n")]);
    assert_eq!(create(&d, "g1", Tier::Project, "extra", Body::Overlay), [""; 0]);
    assert_eq!(d.read(PROJECT), "workflows: [g1, extra]\n");
}

/// Copies `name` as `new` and checks that both do the same.
#[track_caller]
fn copies(d: &Dirs, name: &str) -> String {
    create(d, name, Tier::Project, "new", Body::Copy);
    let cfg = d.load();
    let (new, old) = (cfg.workflow("new").unwrap(), cfg.workflow(name));
    if let Some(old) = old {
        assert_eq!(new.steps, old.steps);
        assert_eq!((new.pins, new.on_complete), (old.pins, old.on_complete));
    }
    d.read(NEW)
}

#[test]
fn a_copy_of_a_file_is_the_same_bytes() {
    let text = "# 頭\r\ndescription: 'd'   # odd\r\nsteps:\r\n- {name: a, prompt: x}";
    let d = dirs(&[LISTED, (FLOW, text)]);
    assert_eq!(copies(&d, "flow"), text);
}

#[test]
fn a_copy_of_an_inline_workflow_keeps_typed_values() {
    let entry = "    worktree: true\n    branch: \"12\"\n    retry: {max_attempts: 2}\n    steps:\n      # dropped\n      - name: a\n        human: true\n        prompt: |\n          one\n\n            two\n";
    for (head, pad) in [("workflows:\n  - name: old\n", ""), ("workflows:\n  - old:\n", "  ")] {
        let body: String = entry.lines().map(|l| format!("{pad}{l}\n")).collect();
        let d = dirs(&[(PROJECT, &format!("{head}{body}"))]);
        let text = copies(&d, "old");
        assert!(text.starts_with("worktree: true\nbranch: \"12\"\nretry:\n  max_attempts: 2\nsteps:\n  - name: a\n    human: true\n"), "{text}");
    }
}

const BASE: &str = "description: base\non_complete: none\nsteps:\n  - {name: one, prompt: p1}\n  - {name: two, prompt: p2, timeout: 1h}\n  - {name: three, prompt: p3}\n";

#[test]
fn a_copy_of_an_overlay_is_flat() {
    let overlay = "description: mine\noverlay:\n  patch:\n    two: {based_on: old, prompt_append: more, timeout: 2h}\n  remove: [one]\n  insert:\n    - {after: two, step: {name: x, prompt: px}}\n    - {before: two, step: {name: y, prompt: py}}\n";
    let d = dirs(&[(GLOBAL, "workflows: [flow]\n"), (GLOBAL_FLOW, BASE), LISTED, (FLOW, overlay)]);
    let text = copies(&d, "flow");
    assert!(!text.contains("overlay") && !text.contains("based_on") && !text.contains("prompt_append"), "{text}");
    assert!(text.starts_with("description: mine\non_complete: none\nsteps:\n  - name: y\n"), "{text}");
}

#[test]
fn a_copy_of_bare_references_is_flat() {
    let d = dirs(&[(GLOBAL, "workflows: [flow]\n"), (GLOBAL_FLOW, BASE), LISTED, (FLOW, "steps:\n  - two\n  - {name: own, prompt: x}\n  - one\n")]);
    let text = copies(&d, "flow");
    assert!(text.contains("timeout: 1h") && text.contains("name: own"), "{text}");
}

#[test]
fn a_copy_of_the_built_in_workflow_is_its_step() {
    let d = dirs(&[(PROJECT, "")]);
    let text = copies(&d, "default");
    assert!(text.starts_with("steps:\n  - name: implementing\n    prompt: |-\n      Implement the task"), "{text}");
}

#[test]
fn a_copy_can_go_global() {
    let d = dirs(&[(GLOBAL, ""), LISTED, (FLOW, BASE)]);
    create(&d, "flow", Tier::Global, "new", Body::Copy);
    assert_eq!((d.read(GLOBAL_NEW).as_str(), d.read(GLOBAL).as_str()), (BASE, "workflows:\n  - new\n"));
    assert_eq!(d.read(PROJECT), "workflows: [flow, new]\n");
    let cfg = d.load();
    assert_eq!(cfg.workflow("new").unwrap().steps, cfg.workflow("flow").unwrap().steps);
}

#[test]
fn a_creation_with_other_effects_is_refused() {
    let d = dirs(&[(NEW, ONE)]);
    let load = |config: &str| {
        d.write(PROJECT, config);
        d.load()
    };
    let why = |r: Result<(), SaveError>| r.map_err(|e| e.to_string());
    let (a, b) = (flow("a"), flow("b"));
    let old = load(&format!("workflows:\n{a}{b}"));
    let compare = |now: &str| why(create::compare(&old, &load(now), "new"));
    assert_eq!(compare(&format!("workflows:\n{a}{b}  - new\n")), Ok(()));
    assert_eq!(compare(&format!("workflows:\n{b}  - new\n")), Err(messages::new_hides(&["a".to_owned()])));
    assert_eq!(compare(&format!("workflows:\n{b}{a}  - new\n")), Err(messages::NEW_CHANGES_OTHERS.to_owned()));
    let changed = b.replace("prompt: x", "prompt: y");
    assert_eq!(compare(&format!("workflows:\n{a}{changed}  - new\n")), Err(messages::NEW_CHANGES_OTHERS.to_owned()));

    let now = load("workflows: [new]\n");
    let new = now.workflow("new").unwrap();
    assert_eq!(why(create::arrives(&now, "new", Some(&new))), Ok(()));
    assert_eq!(why(create::arrives(&now, "new", old.workflow("a").as_ref())), Err(messages::NEW_COPY_DIFFERS.to_owned()));
    // Its file alone leaves it hidden.
    assert_eq!(why(create::arrives(&old, "new", Some(&new))), Err(messages::NEW_NOT_LISTED.to_owned()));
}

#[test]
fn a_copy_that_only_works_in_the_project_does_not_go_global() {
    let d = dirs(&[(GLOBAL, ""), (PROJECT, "workflows: [flow]\nagents: {fast: {command: run}}\n"), (FLOW, "agent: fast\nsteps: [{name: a, prompt: x}]\n")]);
    assert!(refused(&d, "flow", Tier::Global, "new", Body::Copy).contains("fast"));
}

#[test]
fn a_creation_is_checked_again_before_it_is_written() {
    let d = dirs(&[LISTED, (FLOW, ONE)]);
    let plan = planned(&d, "flow", Tier::Project, "new", blank()).unwrap();
    d.write(PROJECT, "# mine\nworkflows: [flow]\n");
    let before = d.files();
    assert_eq!(plan.save(&d.env), Err(SaveError::Changed));
    assert_eq!(d.files(), before);
}

#[cfg(unix)]
#[test]
fn a_failed_second_write_takes_the_first_back() {
    use std::os::unix::fs::PermissionsExt;
    let d = dirs(&[LISTED, (FLOW, ONE)]);
    let plan = planned(&d, "flow", Tier::Project, "new", blank()).unwrap();
    std::fs::set_permissions(d.at(PROJECT), std::fs::Permissions::from_mode(0o444)).unwrap();
    let before = d.files();
    assert_eq!(plan.save(&d.env), Err(SaveError::Io(messages::edit_read_only(&d.at(PROJECT)))));
    assert_eq!(d.files(), before);
}

#[cfg(unix)]
#[test]
fn a_failed_undo_puts_the_edit_back() {
    use std::os::unix::fs::PermissionsExt;
    let d = dirs(&[LISTED, (FLOW, ONE)]);
    let undo = planned(&d, "flow", Tier::Project, "new", blank()).unwrap().save(&d.env).unwrap();
    let written = d.files();
    let dir = d.at("project/.sakusen/workflows");
    let mode = |mode| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
    // The listing is restored first; the new file cannot be deleted.
    mode(0o555);
    let got = undo.revert();
    mode(0o755);
    assert!(matches!(&got, Err(SaveError::Io(e)) if e.contains("new.yml")), "{got:?}");
    assert_eq!(d.files(), written);
    undo.revert().unwrap();
    assert_eq!(d.read(PROJECT), LISTED.1);
}

#[cfg(unix)]
#[test]
fn undo_needs_every_file_as_it_was_written() {
    use std::os::unix::fs::PermissionsExt;
    for touched in [NEW, PROJECT] {
        let d = dirs(&[(FLOW, ONE), ("dotfiles/sakusen.yml", "workflows: [flow]\n")]);
        std::fs::set_permissions(d.at("dotfiles/sakusen.yml"), std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(d.at("dotfiles/sakusen.yml"), d.at(PROJECT)).unwrap();
        let undo = planned(&d, "flow", Tier::Project, "new", blank()).unwrap().save(&d.env).unwrap();
        assert_eq!(undo.files().collect::<Vec<_>>(), [d.at(NEW), d.at(PROJECT)]);
        assert!(d.at(PROJECT).symlink_metadata().unwrap().is_symlink());
        assert_eq!(d.at(PROJECT).metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let text = d.read(touched);
        d.write(touched, &format!("{text}# more\n"));
        let before = d.files();
        assert_eq!(undo.revert(), Err(SaveError::Changed));
        assert_eq!(d.files(), before);
        d.write(touched, &text);
        undo.revert().unwrap();
        assert_eq!(d.read(PROJECT), "workflows: [flow]\n");
        assert!(!d.at(NEW).exists());
    }
}
