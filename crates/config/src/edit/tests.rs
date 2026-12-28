use super::*;
use crate::{Mode, load_tracked};
use std::collections::BTreeMap;

pub(super) struct Dirs {
    pub(super) tmp: tempfile::TempDir,
    pub(super) env: Env,
}

pub(super) const PROJECT: &str = "project/.sakusen.yml";
pub(super) const FLOW: &str = "project/.sakusen/workflows/flow.yml";
pub(super) const GLOBAL: &str = "home/.sakusen.yml";
pub(super) const GLOBAL_FLOW: &str = "home/.sakusen/workflows/flow.yml";

/// A HOME and a project holding `files`, keyed `home/…` or `project/…`.
pub(super) fn dirs(files: &[(&str, &str)]) -> Dirs {
    let tmp = tempfile::tempdir().unwrap();
    let env = Env::from_vars(Some(tmp.path().join("home").into_os_string()), None, tmp.path().to_path_buf());
    std::fs::create_dir_all(tmp.path().join("project")).unwrap();
    let d = Dirs { tmp, env };
    files.iter().for_each(|(path, text)| d.write(path, text));
    d
}

impl Dirs {
    pub(super) fn at(&self, path: &str) -> PathBuf {
        self.tmp.path().join(path)
    }

    pub(super) fn write(&self, path: &str, text: &str) {
        let path = self.at(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub(super) fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.at(path)).unwrap()
    }

    pub(super) fn load(&self) -> Config {
        load(&self.env, &self.at("project")).unwrap()
    }

    fn plan(&self, target: &Target) -> Result<Plan, EditError> {
        plan(&self.env, &self.at("project"), "flow", target)
    }

    fn direct(&self, target: &Target) -> Draft {
        match self.plan(target) {
            Ok(Plan::Direct(draft)) => *draft,
            other => panic!("not direct: {other:?}"),
        }
    }

    /// The project and global sides of an inherited prompt.
    fn choice(&self, target: &Target) -> (Result<Box<Draft>, String>, Result<Box<Draft>, String>) {
        match self.plan(target) {
            Ok(Plan::Choose { project, global }) => (project, global),
            other => panic!("no choice: {other:?}"),
        }
    }

    fn save(&self, draft: &Draft, text: &str) -> Undo {
        match draft.save(&self.env, text) {
            Ok(Saved::Written(undo)) => undo,
            other => panic!("not written: {other:?} for {text:?}"),
        }
    }

    fn text(&self, target: &Target) -> String {
        prompt(&self.load().workflow("flow").unwrap(), target).unwrap().to_owned()
    }

    /// Every file under the directories.
    pub(super) fn files(&self) -> BTreeMap<PathBuf, String> {
        let mut out = BTreeMap::new();
        let mut dirs = vec![self.tmp.path().to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    out.insert(path.clone(), std::fs::read_to_string(path).unwrap_or_default());
                }
            }
        }
        out
    }
}

pub(super) fn step(name: &str) -> Target {
    Target::Step(name.to_owned())
}

pub(super) fn child(step: &str, child: &str) -> Target {
    Target::Child { step: step.to_owned(), child: child.to_owned() }
}

pub(super) const LISTED: (&str, &str) = (PROJECT, "workflows: [flow]\n");

/// Saves `new` over the prompt of step `b` in a file of `head`, `old` and
/// `tail`, and expects exactly `want` between the same bytes.
#[track_caller]
fn replaces(head: &str, tail: &str, old: &str, new: &str, want: &str) {
    let d = dirs(&[LISTED, (FLOW, &format!("{head}{old}{tail}"))]);
    d.save(&d.direct(&step("b")), new);
    assert_eq!(d.read(FLOW), format!("{head}{want}{tail}"), "{old:?} -> {new:?}");
    assert_eq!(d.text(&step("b")), new);
}

// A comment and a blank line come before the step.
const HEAD: &str = "# 頭 flow\nsteps:\n  - name: a # first\n    prompt: keep\n\n  # about b\n  - name: b\n";
const TAIL: &str = "    # after b\n    timeout: 45m   # odd   spacing\n\n\n  # about c\n  - {name: c,   prompt: 'c'}\n";

#[test]
fn values_keep_their_style_and_everything_around_them() {
    let cases = [
        // (old value, new text, new value)
        ("    prompt: |\n      one\n      two\n", "one\n\n  two # {{task.input}}: 'x'\nend\n", "    prompt: |\n      one\n\n        two # {{task.input}}: 'x'\n      end\n"),
        ("    prompt: |  # note\n        deep\n", "日本 🚀\n", "    prompt: |  # note\n        日本 🚀\n"),
        ("    prompt: |-\n      one\n", "two\nthree", "    prompt: |-\n      two\n      three\n"),
        ("    prompt: |+\n      one\n\n", "two\n\n\n", "    prompt: |+\n      two\n\n\n"),
        ("    prompt: |+\n      one\n\n", "two\n", "    prompt: |+\n      two\n"),
        ("    prompt: |2\n        one\n      two\n", "  x\ny\n", "    prompt: |2\n        x\n      y\n"),
        ("    prompt: |\n\n      one\n", "\n\ntwo\n", "    prompt: |\n\n\n      two\n"),
        ("    prompt: >\n      one\n      two\n", "one\ntwo\n\nthree\n  - in\n  - der\nend\n", "    prompt: >\n      one\n\n      two\n\n\n      three\n        - in\n        - der\n      end\n"),
        ("    prompt: >-\n      one\n", "two", "    prompt: >-\n      two\n"),
        ("    prompt: one # why\n", "two {{x}}", "    prompt: two {{x}} # why\n"),
        ("    prompt: one\n      and more\n", "two", "    prompt: two\n"),
        ("    prompt: 'it''s'  # why\n", "it's: #1", "    prompt: 'it''s: #1'  # why\n"),
        ("    prompt: \"a\\tb\"\n", "say \"x\\y\"\n\nend", "    prompt: \"say \\\"x\\\\y\\\"\\n\\nend\"\n"),
        ("    prompt: ~\n", "two", "    prompt: two\n"),
        ("    prompt:   # todo\n", "two", "    prompt: two   # todo\n"),
        ("    prompt: !!str one\n", "two", "    prompt: !!str two\n"),
    ];
    for (old, new, want) in cases {
        replaces(HEAD, TAIL, old, new, want);
    }
}

#[test]
fn values_change_style_only_when_the_text_needs_it() {
    let cases = [
        // More text than one line holds.
        ("    prompt: one # why\n", "a\n\nb", "    prompt: |- # why\n      a\n\n      b\n"),
        ("    prompt: 'one'\n", "a\nb", "    prompt: |-\n      a\n      b\n"),
        // Text that is something else when plain.
        ("    prompt: one\n", "a: b", "    prompt: |-\n      a: b\n"),
        ("    prompt: one\n", "yes", "    prompt: |-\n      yes\n"),
        // A header that no longer fits.
        ("    prompt: |\n      one\n", "a\n\n\n", "    prompt: |+\n      a\n\n\n"),
        ("    prompt: |-\n      one\n", "a\n\n\n", "    prompt: |+\n      a\n\n\n"),
        ("    prompt: |\n      one\n", "  a\nb\n", "    prompt: |2\n        a\n      b\n"),
        // Only quotes hold a carriage return.
        ("    prompt: |-\n      one\n      two\n", "a\r\nb", "    prompt: \"a\\r\\nb\"\n"),
    ];
    for (old, new, want) in cases {
        // One trailing newline is an editor's, so the text's own come on top.
        let editor = if new.ends_with("\n\n\n") && old.contains("|-") { "\n" } else { "" };
        let d = dirs(&[LISTED, (FLOW, &format!("{}{old}{TAIL}", HEAD))]);
        d.save(&d.direct(&step("b")), &format!("{new}{editor}"));
        assert_eq!(d.read(FLOW), format!("{}{want}{TAIL}", HEAD), "{old:?} -> {new:?}");
        assert_eq!(d.text(&step("b")), new);
    }
}

#[test]
fn any_text_fits_any_style() {
    let styles = ["|\n      one\n", "|-\n      one\n", "|+\n      one\n\n", ">\n      one\n", ">-\n      one\n      two\n", "one\n", "'one'\n", "\"one\"\n", "\n", "|\n"];
    let texts = [
        "x", "- x", "# x", "a #b", "a: b", "{{task.input}}", "{x", "'", "\"", "\\n", "null", "~", "1", "|", "> x", "%", "@x", "&a", "*a", "!t", "x ", " x",
        "\tx", "a\n\n\nb", "a\n  b\n\n  c\n\nd", "\n\n  a", "a\n   \nb", "   \na", "---\na", "a\n...\nb", "# a\n# b", "日本\n🚀 👩‍💻", "a\u{7}b", "a\u{85}b\nc", "a\u{2028}b", "a\tb\n\tc",
    ];
    let check = |old: &str| {
        let file = format!("{HEAD}    prompt: {old}{TAIL}");
        let d = dirs(&[LISTED, (FLOW, &file)]);
        let draft = d.direct(&step("b"));
        for text in texts {
            for text in [text.to_owned(), format!("{text}\n"), format!("{text}\n\n\n")] {
                d.save(&draft, &text);
                let now = d.read(FLOW);
                assert!(now.starts_with(HEAD) && now.ends_with(TAIL), "{old:?} {text:?}: {now}");
                assert_eq!(d.text(&step("b")), draft.normalised(&text));
                d.write(FLOW, &file);
            }
        }
    };
    // Every write is synced to disk, which is slow one after the other.
    std::thread::scope(|s| styles.iter().for_each(|old| drop(s.spawn(move || check(old)))));
}

#[test]
fn a_kept_blank_line_reuses_the_one_that_follows() {
    let head = "steps:\n  - name: b\n";
    let tail = "\n  - {name: c, prompt: c}\n";
    replaces(head, tail, "    prompt: |\n      one\n", "a\n\n", "    prompt: |+\n      a\n");
    // Without one to keep, it stays outside the value.
    replaces(head, tail, "    prompt: one\n", "a\nb", "    prompt: |-\n      a\n      b\n");
    replaces(head, tail, "    prompt: |\n      one\n", " a\n", "    prompt: |2\n       a\n");
}

#[test]
fn line_endings_and_a_missing_last_newline_stay() {
    let crlf = |s: &str| s.replace('\n', "\r\n");
    let d = dirs(&[LISTED, (FLOW, &crlf("steps:\n  - name: b\n    prompt: |\n      one\n\n  - {name: c, prompt: c}\n"))]);
    d.save(&d.direct(&step("b")), "a\n\nb\n");
    assert_eq!(d.read(FLOW), crlf("steps:\n  - name: b\n    prompt: |\n      a\n\n      b\n\n  - {name: c, prompt: c}\n"));

    for (old, new, want) in [("|\n      one", "a\nb\n", "|\n      a\n      b"), ("one", "a\nb", "|-\n      a\n      b"), ("one", "two", "two")] {
        let d = dirs(&[LISTED, (FLOW, &format!("steps:\n  - name: b\n    prompt: {old}"))]);
        d.save(&d.direct(&step("b")), new);
        assert_eq!(d.read(FLOW), format!("steps:\n  - name: b\n    prompt: {want}"));
        assert_eq!(d.text(&step("b")), new);
    }
}

#[test]
fn a_missing_prompt_is_added_after_the_steps_last_line() {
    let files = |step: &str, rest: &str| format!("steps:\n  - {step}{rest}");
    let rest = "\n    # about c\n  - {name: c, prompt: c}\n";
    let own = "name: b\n    description: |\n      # text\n\n      more\n";
    let want = format!("{own}    prompt: |-\n      a\n      b\n");
    let d = dirs(&[LISTED, (FLOW, &files(own, rest))]);
    d.save(&d.direct(&step("b")), "a\nb");
    assert_eq!(d.read(FLOW), files(&want, rest));

    // Neither a quoted string's nor a listed block scalar's last lines are comments.
    let quoted = "name: b\n    description: \"x\n      # y\"\n";
    let d = dirs(&[LISTED, (FLOW, &files(quoted, rest))]);
    d.save(&d.direct(&step("b")), "a");
    assert_eq!(d.read(FLOW), files(&format!("{quoted}    prompt: |-\n      a\n"), rest));
    let list = "name: b\n    notes:\n      - |\n        x\n        # y\n";
    let path = [key("steps"), Seg::At(0), key("prompt")];
    let got = change::apply(&files(list, rest), &path, &New::Text("a".to_owned()));
    assert_eq!(got, Ok(files(&format!("{list}    prompt: |-\n      a\n"), rest)));

    let d = dirs(&[LISTED, (FLOW, "steps:\n  - {name: b, timeout: 1h} # flow\n  - { name: c }\n")]);
    d.save(&d.direct(&step("b")), "a: {x}\nb");
    d.save(&d.direct(&step("c")), "c");
    assert_eq!(d.read(FLOW), "steps:\n  - {prompt: \"a: {x}\\nb\", name: b, timeout: 1h} # flow\n  - { prompt: \"c\", name: c }\n");
}

#[test]
fn an_added_prompt_holds_any_text() {
    let missing = dirs(&[LISTED, (FLOW, "steps:\n  - name: b\n")]);
    let patch = overlaid("overlay:\n  patch: {}\n");
    for text in ["  lead\nx", "x\r\ny", "a\n\n\nb", "a\n\n"] {
        let undo = missing.save(&missing.direct(&step("b")), &format!("{text}\n"));
        assert_eq!(missing.text(&step("b")), text);
        undo.revert().unwrap();
        let undo = patch.save(&patch.choice(&step("one")).0.unwrap(), &format!("{text}\n"));
        assert_eq!(patch.text(&step("one")), text);
        undo.revert().unwrap();
    }
}

#[test]
fn an_editors_last_newline_follows_the_prompt() {
    for (old, same, typed, want) in [("|\n      one\n", "one", "two", "two\n"), ("|-\n      one\n", "one\n", "two\n", "two")] {
        let d = dirs(&[LISTED, (FLOW, &format!("steps:\n  - name: b\n    prompt: {old}"))]);
        let draft = d.direct(&step("b"));
        assert_eq!(draft.save(&d.env, same), Ok(Saved::Unchanged));
        d.save(&draft, typed);
        assert_eq!(d.text(&step("b")), want);
    }
}

#[test]
fn a_byte_order_mark_stays() {
    let rest = "steps: [{name: b, prompt: x}]\n";
    let d = dirs(&[LISTED, (FLOW, &format!("\u{feff}summarizer_prompt: |\n  old\n{rest}"))]);
    d.save(&d.direct(&Target::OnComplete), "new\n");
    assert_eq!(d.read(FLOW), format!("\u{feff}summarizer_prompt: |\n  new\n{rest}"));
}

#[test]
fn flow_style_steps_take_one_line() {
    replaces("steps: [{name: a}, {name: b, ", ", timeout: 1h}]\n", "prompt: one", "two", "prompt: two");
    replaces("steps: [{name: a}, {name: b, ", ", timeout: 1h}]\n", "prompt: one", "a, b", "prompt: \"a, b\"");
    replaces("steps: [{name: a}, {name: b, ", "}]\n", "prompt: one", "a\nb", "prompt: \"a\\nb\"");
}

const NESTED: &str = "summarizer_prompt: >-\n  sum\nsteps:\n  - name: group\n    parallel:\n      branches:\n        - name: x # one\n          prompt: |\n            px\n        - {name: y, prompt: py}\n  - {name: src, prompt: items}\n  - name: out\n    fanout: {from: src, workflow: kid, input: old}\n  - name: plain\n    fanout:\n      from: src\n      workflow: kid\n  - name: nodes\n    fanout:\n      workflow: kid\n      nodes:\n        - name: n\n          input: 'in'\n";

#[test]
fn every_kind_of_node_is_edited_where_it_is_written() {
    let cases = [
        (child("group", "x"), "new\n", ("            px\n", "            new\n")),
        (child("group", "y"), "new", ("prompt: py", "prompt: new")),
        (step("out"), "T {{item.input}}", ("input: old", "input: \"T {{item.input}}\"")),
        (step("plain"), "T\n{{item.input}}", ("      workflow: kid\n  - name: nodes", "      workflow: kid\n      input: |-\n        T\n        {{item.input}}\n  - name: nodes")),
        (child("nodes", "n"), "new", ("input: 'in'", "input: 'new'")),
        (Target::OnComplete, "new", (">-\n  sum\n", ">-\n  new\n")),
    ];
    for (target, new, (old, want)) in cases {
        let d = dirs(&[(PROJECT, "workflows: [flow, kid]\n"), (FLOW, NESTED), ("project/.sakusen/workflows/kid.yml", "steps: [{name: k, prompt: k}]\n")]);
        let draft = d.direct(&target);
        if target == step("plain") {
            assert_eq!(draft.text(), "{{item.input}}");
            assert_eq!(draft.save(&d.env, "{{item.input}}\n"), Ok(Saved::Unchanged));
        }
        d.save(&draft, new);
        assert_eq!(d.read(FLOW), NESTED.replacen(old, want, 1), "{target:?}");
        assert_eq!(d.text(&target), new);
    }
    let d = dirs(&[(PROJECT, "workflows: [flow, kid]\n"), (FLOW, NESTED), ("project/.sakusen/workflows/kid.yml", "steps: [{name: k, prompt: k}]\n")]);
    assert_eq!(d.plan(&step("group")), Err(EditError::NoPrompt(messages::EDIT_GROUP)));
    assert_eq!(d.plan(&step("nodes")), Err(EditError::NoPrompt(messages::EDIT_FANOUT)));
    assert!(matches!(d.plan(&step("gone")), Err(EditError::Missing(_))));
}

#[test]
fn an_unset_summarizer_prompt_is_added_to_the_projects_definition() {
    let d = dirs(&[LISTED, (FLOW, "steps:\n  - {name: b, prompt: x}\n\n# end\n")]);
    let draft = d.direct(&Target::OnComplete);
    assert_eq!((draft.text(), draft.save(&d.env, "\n")), ("", Ok(Saved::Unchanged)));
    d.save(&draft, "sum it\n");
    assert_eq!(d.read(FLOW), "steps:\n  - {name: b, prompt: x}\nsummarizer_prompt: |-\n  sum it\n\n# end\n");
}

#[test]
fn an_unset_summarizer_prompt_of_a_global_workflow_asks() {
    let base = "steps: [{name: one, prompt: x}]\n";
    let d = dirs(&[HOME[0], (GLOBAL_FLOW, base), LISTED]);
    let (project, global) = d.choice(&Target::OnComplete);
    assert_eq!((project.unwrap().file(), global.unwrap().file()), (d.at(FLOW).as_path(), d.at(GLOBAL_FLOW).as_path()));
    d.write(FLOW, "overlay: {}\n");
    d.save(&d.direct(&Target::OnComplete), "mine");
    assert_eq!(d.read(FLOW), "overlay: {}\nsummarizer_prompt: |-\n  mine\n");
    assert_eq!(d.read(GLOBAL_FLOW), base);
}

// --- inline workflows ---

#[test]
fn inline_entries_are_edited_in_every_shape() {
    let shapes = [
        "  - name: flow\n    steps:\n      - name: b\n        prompt: old\n",
        "  - flow:\n      steps:\n        - name: b\n          prompt: old\n",
        "  - flow: {steps: [{name: b, prompt: old}]}\n",
        "  - steps: [{name: b, prompt: old}]\n    name: flow\n",
        "  - extra:\n    name: flow\n    steps: [{name: b, prompt: old}]\n",
        "  - {steps: [{name: b, prompt: old}], name: flow}\n",
    ];
    for shape in shapes {
        for (path, other) in [(PROJECT, None), (GLOBAL, Some(PROJECT))] {
            let text = format!("# c\nworkflows:\n  - {{name: one, steps: [{{name: b, prompt: old}}]}}\n{shape}\non_complete: none # last\n");
            let mut files = vec![(path, text.as_str())];
            files.extend(other.map(|p| (p, "workflows: [flow]\n")));
            let d = dirs(&files);
            let draft = if other.is_some() { *d.choice(&step("b")).1.unwrap() } else { d.direct(&step("b")) };
            d.save(&draft, "new");
            let (head, tail) = text.rsplit_once("old").unwrap();
            assert_eq!(d.read(path), format!("{head}new{tail}"), "{shape}");
            assert_eq!(d.text(&step("b")), "new");
        }
    }
}

// --- overlays ---

const BASE: &str = "summarizer_prompt: base sum\nsteps:\n  - {name: one, prompt: base one}\n  - {name: two, prompt: base two}\n  - {name: y, prompt: base y}\n  - {name: \"1\", prompt: base 1}\n  - name: group\n    parallel: {branches: [{name: x, prompt: px}]}\n";
const HOME: [(&str, &str); 2] = [(GLOBAL, "workflows: [flow]\n"), (GLOBAL_FLOW, BASE)];

fn overlaid(text: &str) -> Dirs {
    dirs(&[HOME[0], HOME[1], LISTED, (FLOW, text)])
}

pub(super) fn fingerprint(name: &str) -> String {
    let d = dirs(&[HOME[0], HOME[1], (PROJECT, "")]);
    let wf = d.load().workflow("flow").unwrap();
    overlay::fingerprint(wf.steps.iter().find(|s| s.name == name).unwrap())
}

#[test]
fn a_patched_step_is_edited_in_its_patch() {
    let file = "# mine\noverlay:\n  patch:\n    # why\n    one:\n      based_on: stale\n      prompt: |\n        mine\n    two: {prompt_append: more} # add\n  insert:\n    - after: one\n      step: # new\n        name: new\n        prompt: inserted\n";
    let d = overlaid(file);
    let one = d.direct(&step("one"));
    assert_eq!((one.text(), one.appends(), one.tier()), ("mine\n", false, Tier::Project));
    d.save(&one, "ours\n");
    let two = d.direct(&step("two"));
    assert_eq!((two.text(), two.appends()), ("more", true));
    d.save(&two, "less");
    d.save(&d.direct(&step("new")), "in\nserted");
    let want = file
        .replace("        mine\n", "        ours\n")
        .replace("prompt_append: more", "prompt_append: less")
        .replace("prompt: inserted\n", "prompt: |-\n          in\n          serted\n");
    assert_eq!(d.read(FLOW), want);
    assert_eq!(d.text(&step("two")), "base two\n\nless");
    assert_eq!(d.read(GLOBAL_FLOW), BASE);
}

#[test]
fn a_patch_without_a_prompt_gets_one_and_keeps_its_based_on() {
    let d = overlaid("overlay:\n  patch:\n    one:\n      timeout: 1h\n    two: {timeout: 1h}\n");
    let draft = d.direct(&step("one"));
    assert_eq!(draft.text(), "base one");
    d.save(&draft, "mine");
    d.save(&d.direct(&step("two")), "ours");
    assert_eq!(
        d.read(FLOW),
        "overlay:\n  patch:\n    one:\n      timeout: 1h\n      prompt: |-\n        mine\n    two: {prompt: \"ours\", timeout: 1h}\n"
    );
}

#[test]
fn an_inherited_step_gets_a_patch_in_the_overlay() {
    let hash = fingerprint("one");
    let entry = |pad: &str| format!("{pad}one:\n{pad}  based_on: {hash}\n{pad}  prompt: |-\n{pad}    mine\n");
    let cases = [
        (
            "overlay:\n  patch:\n    two: {prompt: x}\n\n  # inserts\n  insert: []\n".to_owned(),
            format!("overlay:\n  patch:\n    two: {{prompt: x}}\n{}\n  # inserts\n  insert: []\n", entry("    ")),
        ),
        ("overlay:\n  remove: [two]\n".to_owned(), format!("overlay:\n  remove: [two]\n  patch:\n{}", entry("    "))),
        ("overlay: {} # empty\n".to_owned(), format!("overlay: # empty\n  patch:\n{}", entry("    "))),
        ("overlay:\n  patch:\n  remove: [two]\n".to_owned(), format!("overlay:\n  patch:\n{}  remove: [two]\n", entry("    "))),
        (
            "overlay: {remove: [two]}\n".to_owned(),
            format!("overlay: {{patch: {{one: {{based_on: {hash}, prompt: \"mine\"}}}}, remove: [two]}}\n"),
        ),
    ];
    for (old, want) in cases {
        let d = overlaid(&old);
        let (project, global) = d.choice(&step("one"));
        assert_eq!(global.unwrap().file(), d.at(GLOBAL_FLOW));
        d.save(&project.unwrap(), "mine");
        assert_eq!(d.read(FLOW), want, "{old}");
        assert_eq!(d.text(&step("one")), "mine");
        let warnings = diagnose(&d.env, &d.at(PROJECT), Scope::Merged).unwrap();
        assert!(!warnings.iter().any(|w| w.message.contains("step \"one\"")), "{warnings:?}");
        assert_eq!(d.read(GLOBAL_FLOW), BASE);
    }
    // The same, in an inline overlay.
    let inline = "workflows:\n  - name: flow\n    overlay: {}\n";
    let d = dirs(&[HOME[0], HOME[1], (PROJECT, inline)]);
    d.save(&d.choice(&step("one")).0.unwrap(), "mine");
    assert_eq!(d.read(PROJECT), format!("workflows:\n  - name: flow\n    overlay:\n      patch:\n{}", entry("        ")));
}

#[test]
fn step_names_and_fingerprints_stay_strings() {
    let d = overlaid("overlay: {}\n");
    for name in ["y", "1"] {
        d.save(&d.choice(&step(name)).0.unwrap(), "mine");
        assert_eq!(d.text(&step(name)), "mine");
    }
    let text = d.read(FLOW);
    assert!(text.contains("\n    \"y\":\n") && text.contains("\n    \"1\":\n"), "{text}");

    let base = |i: usize| format!("steps: [{{name: one, prompt: p{i}}}]\n");
    let digits = |i: &usize| {
        let d = dirs(&[(PROJECT, "workflows: [flow]\n"), (FLOW, &base(*i))]);
        let wf = d.load().workflow("flow").unwrap();
        overlay::fingerprint(&wf.steps[0]).bytes().all(|b| b.is_ascii_digit())
    };
    let i = (0..5000).find(digits).expect("some fingerprint has only digits");
    let d = dirs(&[HOME[0], (GLOBAL_FLOW, &base(i)), LISTED]);
    d.save(&d.choice(&step("one")).0.unwrap(), "mine");
    let text = d.read(FLOW);
    assert!(text.contains("based_on: \""), "{text}");
    assert_eq!(diagnose(&d.env, &d.at(PROJECT), Scope::Merged).unwrap(), []);
}

#[test]
fn an_adopted_workflow_gets_an_overlay_file() {
    let home = "workflows: [first, flow, last]\n";
    let small = "steps: [{name: a, prompt: x}]\n";
    let all = [
        (GLOBAL, home),
        (GLOBAL_FLOW, BASE),
        ("home/.sakusen/workflows/first.yml", small),
        ("home/.sakusen/workflows/last.yml", small),
    ];
    for project in ["workflows: [last, flow, first]\n", "workflows:\n  - flow:\n  - first\n"] {
        let mut files = all.to_vec();
        files.push((PROJECT, project));
        let d = dirs(&files);
        let before = d.load();
        let draft = d.choice(&step("one")).0.unwrap();
        assert!(!d.at("project/.sakusen").exists(), "planning writes nothing");
        let undo = d.save(&draft, "mine");
        let hash = fingerprint("one");
        assert_eq!(d.read(FLOW), format!("overlay:\n  patch:\n    one:\n      based_on: {hash}\n      prompt: |-\n        mine\n"));
        let after = d.load();
        assert_eq!(listing(&before), listing(&after));
        assert_eq!(before.workflow("").unwrap().name, after.workflow("").unwrap().name);
        assert_eq!(d.text(&step("one")), "mine");
        assert_eq!(diagnose(&d.env, &d.at(PROJECT), Scope::Merged).unwrap(), []);
        assert_eq!(d.read(GLOBAL_FLOW), BASE);
        undo.revert().unwrap();
        assert!(!d.at(FLOW).exists());
        assert_eq!(d.load(), before);
    }

    let mut files = all.to_vec();
    files.push(LISTED);
    let d = dirs(&files);
    d.save(&d.choice(&Target::OnComplete).0.unwrap(), "my sum");
    assert_eq!(d.read(FLOW), "overlay: {}\nsummarizer_prompt: |-\n  my sum\n");
    // Now the project sets it.
    assert_eq!(d.direct(&Target::OnComplete).text(), "my sum");
}

#[test]
fn the_global_choice_writes_the_global_file() {
    let d = overlaid("overlay: {remove: [two]}\n");
    d.save(&d.choice(&step("one")).1.unwrap(), "ours");
    d.save(&d.choice(&Target::OnComplete).1.unwrap(), "our sum");
    d.save(&d.choice(&child("group", "x")).1.unwrap(), "our x");
    let want = BASE.replace("base one", "ours").replace("base sum", "our sum").replace("px", "our x");
    assert_eq!(d.read(GLOBAL_FLOW), want);
    assert_eq!(d.read(FLOW), "overlay: {remove: [two]}\n");
}

#[test]
fn a_patched_block_decides_where_its_children_go() {
    let own = "overlay:\n  patch:\n    group:\n      parallel: {branches: [{name: x, prompt: mine}]}\n";
    let d = overlaid(own);
    d.save(&d.direct(&child("group", "x")), "ours");
    assert_eq!(d.read(FLOW), own.replace("mine", "ours"));
    // A patch of other fields leaves the block inherited.
    let d = overlaid("overlay: {patch: {group: {timeout: 1h}}}\n");
    let (project, global) = d.choice(&child("group", "x"));
    assert_eq!(project.unwrap_err(), messages::EDIT_WHOLE_BLOCK);
    d.save(&global.unwrap(), "ours");
    assert_eq!(d.read(GLOBAL_FLOW), BASE.replace("px", "ours"));
}

#[test]
fn a_patched_fanout_decides_where_its_input_goes() {
    let base = "steps:\n  - {name: src, prompt: items}\n  - name: from\n    fanout: {from: src, workflow: kid, input: base from}\n  - name: nodes\n    fanout: {workflow: kid, nodes: [{name: n, input: base n}]}\n";
    let list = "workflows: [flow, kid]\n";
    let small = "steps: [{name: k, prompt: k}]\n";
    let own = "overlay:\n  patch:\n    from:\n      fanout: {from: src, workflow: kid, input: my from}\n    nodes:\n      fanout: {workflow: kid, nodes: [{name: n, input: my n}]}\n";
    let d = dirs(&[(GLOBAL, list), (GLOBAL_FLOW, base), ("home/.sakusen/workflows/kid.yml", small), (PROJECT, list)]);
    for target in [step("from"), child("nodes", "n")] {
        let (project, global) = d.choice(&target);
        assert_eq!(project.unwrap_err(), messages::EDIT_WHOLE_BLOCK, "{target:?}");
        assert_eq!(global.unwrap().file(), d.at(GLOBAL_FLOW));
    }
    d.write(FLOW, own);
    d.save(&d.direct(&step("from")), "our from");
    d.save(&d.direct(&child("nodes", "n")), "our n");
    assert_eq!(d.read(FLOW), own.replace("my ", "our "));
    assert_eq!(d.read(GLOBAL_FLOW), base);
}

#[test]
fn an_append_is_checked_with_the_text_before_it() {
    let d = overlaid("overlay:\n  patch:\n    two:\n      prompt_append: |\n        more\n");
    let draft = d.direct(&step("two"));
    let old = d.load();
    let with = |prompt: &str| {
        let mut new = old.clone();
        let wf = new.workflows.iter_mut().find(|w| w.name == "flow").unwrap();
        wf.steps.iter_mut().find(|s| s.name == "two").unwrap().prompt = prompt.to_owned();
        new
    };
    assert!(draft.changes_only_the_prompt(&old, &with("base two\n\nless\n"), "less\n"));
    for wrong in ["less\n", "other\n\nless\n", "base two\n\nmore\n"] {
        assert!(!draft.changes_only_the_prompt(&old, &with(wrong), "less\n"), "{wrong:?}");
    }
    d.save(&draft, "less\n");
    assert_eq!(d.text(&step("two")), "base two\n\nless\n");
}

#[test]
fn a_project_change_without_a_clean_form_says_why() {
    let reason = |files: &[(&str, &str)], workflow: &str, target: &Target| {
        let d = dirs(files);
        let before = d.files();
        let Ok(Plan::Choose { project, global }) = plan(&d.env, &d.at("project"), workflow, target) else {
            panic!("no choice for {workflow}")
        };
        assert!(global.is_ok(), "{global:?}");
        assert_eq!(d.files(), before);
        project.unwrap_err()
    };
    let one = step("one");
    assert_eq!(reason(&HOME, "flow", &one), messages::EDIT_NO_PROJECT_FILE);
    let with = |extra: (&'static str, &'static str)| [HOME[0], HOME[1], extra];
    assert_eq!(reason(&with((PROJECT, "on_complete: none\n")), "flow", &one), messages::EDIT_NOTHING_LISTED);
    let bare = (PROJECT, "workflows:\n  - name: flow\n    steps: [one, {name: own, prompt: x}]\n");
    assert_eq!(reason(&with(bare), "flow", &one), messages::EDIT_BARE_REFERENCE);
    assert_eq!(reason(&with(LISTED), "flow", &child("group", "x")), messages::EDIT_WHOLE_BLOCK);

    let small = "steps: [{name: one, prompt: x}]\n";
    let track = [(GLOBAL, ""), LISTED, (FLOW, small), ("home/.sakusen/tracks/t/workflows/w.yml", small)];
    assert_eq!(reason(&track, "t:w", &one), messages::EDIT_TRACK);
    let named = [(GLOBAL, "workflows: [{name: My Flow, steps: [{name: one, prompt: x}]}]\n"), (PROJECT, "workflows: [My Flow]\n")];
    assert_eq!(reason(&named, "My Flow", &one), messages::EDIT_NOT_KEBAB);
    // An unlisted fanout child comes last; its own file would move it.
    let children = [
        (GLOBAL, "workflows: [zed, flow]\n"),
        (GLOBAL_FLOW, small),
        ("home/.sakusen/workflows/zed.yml", small),
        (PROJECT, "workflows:\n  - name: p\n    steps: [{name: f, fanout: {workflow: zed, nodes: [{name: n, input: i}, {name: m, input: i, workflow: flow}]}}]\n"),
    ];
    assert_eq!(reason(&children, "flow", &one), messages::EDIT_LISTING);
}

#[test]
fn a_project_step_beside_bare_references_is_edited_in_place() {
    let text = "workflows:\n  - name: flow\n    steps: [one, {name: own, prompt: x}]\n";
    let d = dirs(&[HOME[0], HOME[1], (PROJECT, text)]);
    d.save(&d.direct(&step("own")), "z");
    assert_eq!(d.read(PROJECT), text.replace("prompt: x", "prompt: z"));
    d.save(&d.choice(&step("one")).1.unwrap(), "ours");
    assert_eq!(d.text(&step("one")), "ours");
}

#[test]
fn the_built_in_workflow_has_no_file() {
    let d = dirs(&[]);
    let got = plan(&d.env, &d.at("project"), "default", &step("implementing"));
    assert_eq!(got, Err(EditError::NoPrompt(messages::EDIT_BUILTIN)));
}

// --- safety ---

#[test]
fn shared_yaml_is_refused() {
    let cases = [
        ("steps:\n  - {name: a, prompt: &p text}\n  - {name: b, prompt: *p}\n", messages::EDIT_ALIAS),
        ("steps:\n  - {name: b, prompt: &p text}\n  - {name: c, prompt: *p}\n", messages::EDIT_UNSAFE),
        ("steps:\n  - &s {name: a, prompt: x}\n  - {<<: *s, name: b}\n", messages::EDIT_ALIAS),
        ("steps: [{name: b, prompt: x}]\n---\nsteps: []\n", messages::EDIT_MULTIPLE_DOCUMENTS),
    ];
    for (text, why) in cases {
        let d = dirs(&[LISTED, (FLOW, text)]);
        assert_eq!(d.plan(&step("b")), Err(EditError::Unsafe(why.to_owned())), "{text}");
    }
}

#[test]
fn a_rejected_edit_leaves_the_file_alone() {
    let text = "steps: [{name: b, prompt: x}]\n";
    let d = dirs(&[LISTED, (FLOW, text)]);
    let before = d.files();
    let draft = d.direct(&step("b"));
    let Err(SaveError::Invalid(e)) = draft.save(&d.env, "see {{prompt.nope}}") else { panic!("accepted") };
    assert!(e.contains("prompt include {{prompt.nope}} not found"), "{e}");
    assert_eq!(draft.save(&d.env, " \n\n"), Err(SaveError::Empty));
    for same in ["x", "x\n", "x\r\n"] {
        assert_eq!(draft.save(&d.env, same), Ok(Saved::Unchanged));
    }
    assert_eq!(d.files(), before);
}

#[cfg(unix)]
#[test]
fn an_edit_that_changes_another_workflow_is_refused() {
    let text = "steps: [{name: b, prompt: x}]\n";
    let d = dirs(&[(PROJECT, "workflows: [flow, twin]\n"), (FLOW, text)]);
    std::os::unix::fs::symlink(d.at(FLOW), d.at("project/.sakusen/workflows/twin.yml")).unwrap();
    let got = d.direct(&step("b")).save(&d.env, "new");
    assert_eq!(got, Err(SaveError::Unsafe(messages::EDIT_NOT_EFFECTIVE.to_owned())));
    assert_eq!(d.read(FLOW), text);
}

#[test]
fn a_global_edit_must_be_valid_outside_the_project() {
    let d = dirs(&[HOME[0], HOME[1], LISTED, ("project/.sakusen/prompts/only.md", "here\n")]);
    let (project, global) = d.choice(&step("one"));
    let got = global.unwrap().save(&d.env, "see {{prompt.only}}");
    assert!(matches!(&got, Err(SaveError::Invalid(e)) if e.contains("{{prompt.only}}")), "{got:?}");
    assert_eq!(d.read(GLOBAL_FLOW), BASE);
    d.save(&project.unwrap(), "see {{prompt.only}}");
}

#[test]
fn a_failed_read_is_not_reported_as_a_write() {
    let d = dirs(&[LISTED, (FLOW, "steps: [{name: b, prompt: x}]\n")]);
    let draft = d.direct(&step("b"));
    let undo = d.save(&draft, "new");
    std::fs::remove_file(d.at(FLOW)).unwrap();
    std::fs::create_dir(d.at(FLOW)).unwrap();
    let want = format!("read {}: ", d.at(FLOW).display());
    for got in [draft.save(&d.env, "mine").map(drop), undo.revert()] {
        assert!(matches!(&got, Err(SaveError::Io(e)) if e.starts_with(&want)), "{got:?}");
    }
}

#[test]
fn an_error_that_was_there_before_does_not_block() {
    // An empty `.sakusen.yml` loads, but does not validate.
    let d = dirs(&[(PROJECT, ""), (FLOW, "steps: [{name: b, prompt: x}]\n")]);
    assert!(diagnose(&d.env, &d.at(PROJECT), Scope::Merged).is_err());
    d.save(&d.direct(&step("b")), "new");
}

#[test]
fn a_file_changed_underneath_is_kept() {
    let d = dirs(&[LISTED, (FLOW, "steps: [{name: b, prompt: x}]\n")]);
    let draft = d.direct(&step("b"));
    d.write(FLOW, "steps: [{name: b, prompt: theirs}]\n");
    assert_eq!(draft.save(&d.env, "mine"), Err(SaveError::Changed));
    assert_eq!(d.text(&step("b")), "theirs");
    // Planned again, the same text goes in.
    let again = draft.replan(&d.env).unwrap();
    assert_eq!(again.text(), "theirs");
    d.save(&again, "mine");

    let d = dirs(&[HOME[0], HOME[1], LISTED]);
    let draft = d.choice(&step("one")).0.unwrap();
    d.write(FLOW, "overlay: {remove: [two]}\n");
    assert_eq!(draft.save(&d.env, "mine"), Err(SaveError::Changed));
    d.save(&draft.replan(&d.env).unwrap(), "mine");
    assert!(d.read(FLOW).contains("remove: [two]") && d.text(&step("one")) == "mine");
}

#[test]
fn replanning_never_moves_the_text() {
    let d = overlaid("overlay: {patch: {one: {prompt_append: more}}}\n");
    let draft = d.direct(&step("one"));
    d.write(FLOW, "overlay: {patch: {one: {prompt: whole}}}\n");
    assert_eq!(draft.replan(&d.env), Err(EditError::Unsafe(messages::EDIT_MOVED.to_owned())));
}

#[test]
fn replanning_never_changes_the_file() {
    let d = dirs(&[LISTED, (FLOW, "steps: [{name: b, prompt: x}]\n")]);
    let draft = d.direct(&step("b"));
    std::fs::remove_file(d.at(FLOW)).unwrap();
    d.write(PROJECT, "workflows:\n  - name: flow\n    steps: [{name: b, prompt: x}]\n");
    assert_eq!(draft.replan(&d.env), Err(EditError::Unsafe(messages::EDIT_MOVED.to_owned())));
}

#[test]
fn undo_restores_the_bytes_unless_the_file_changed() {
    let text = "steps: [{name: b, prompt: x}] # é\r\n";
    let d = dirs(&[LISTED, (FLOW, text)]);
    let undo = d.save(&d.direct(&step("b")), "new");
    undo.revert().unwrap();
    assert_eq!(d.read(FLOW), text);
    let undo = d.save(&d.direct(&step("b")), "new");
    d.write(FLOW, "steps: [{name: b, prompt: theirs}]\n");
    assert_eq!(undo.revert(), Err(SaveError::Changed));
    assert_eq!(d.text(&step("b")), "theirs");
    std::fs::remove_file(d.at(FLOW)).unwrap();
    assert_eq!(undo.revert(), Err(SaveError::Changed));
}

#[cfg(unix)]
#[test]
fn symlinks_and_permissions_survive() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let text = "steps: [{name: b, prompt: x}]\n";
    let d = dirs(&[LISTED, ("dots/flows/real.yml", text), ("project/.sakusen/workflows/z.yml", text)]);
    symlink(d.at("dots/flows/real.yml"), d.at(FLOW)).unwrap();
    let mode = |m| std::fs::set_permissions(d.at("dots/flows/real.yml"), std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o640);
    let undo = d.save(&d.direct(&step("b")), "new");
    let meta = std::fs::metadata(d.at("dots/flows/real.yml")).unwrap();
    assert!(d.at(FLOW).symlink_metadata().unwrap().is_symlink());
    assert_eq!(meta.permissions().mode() & 0o777, 0o640);
    assert_eq!(d.read("dots/flows/real.yml"), text.replace("prompt: x", "prompt: new"));
    undo.revert().unwrap();
    assert!(d.at(FLOW).symlink_metadata().unwrap().is_symlink());

    mode(0o440);
    let before = d.files();
    let got = d.direct(&step("b")).save(&d.env, "new");
    assert_eq!(got, Err(SaveError::Io(messages::edit_read_only(&d.at(FLOW)))));
    assert_eq!(d.files(), before);

    // A dangling link where an overlay file would go is not replaced.
    let d = dirs(&[HOME[0], HOME[1], LISTED, ("project/.sakusen/workflows/z.yml", text)]);
    let draft = d.choice(&step("one")).0.unwrap();
    symlink(d.at("nowhere"), d.at(FLOW)).unwrap();
    assert!(draft.save(&d.env, "mine").is_err());
    assert!(d.at(FLOW).symlink_metadata().unwrap().is_symlink() && !d.at("nowhere").exists());
}

#[cfg(unix)]
#[test]
fn a_failed_write_leaves_no_temporary_file() {
    use std::os::unix::fs::PermissionsExt;
    let d = dirs(&[LISTED, (FLOW, "steps: [{name: b, prompt: x}]\n")]);
    let draft = d.direct(&step("b"));
    let before = d.files();
    let lock = |m| std::fs::set_permissions(d.at("project/.sakusen/workflows"), std::fs::Permissions::from_mode(m)).unwrap();
    lock(0o555);
    let got = draft.save(&d.env, "new");
    lock(0o755);
    assert!(matches!(got, Err(SaveError::Io(_))), "{got:?}");
    assert_eq!(d.files(), before, "the temporary file beside the directory is gone");
    // Loading would fail on a temporary file inside the directory.
    let lock = |m| std::fs::set_permissions(d.at("project/.sakusen"), std::fs::Permissions::from_mode(m)).unwrap();
    lock(0o555);
    let got = draft.save(&d.env, "new");
    lock(0o755);
    assert!(matches!(got, Err(SaveError::Io(_))), "{got:?}");
    d.save(&draft, "new");
    assert_eq!(d.files().len(), before.len());
}

// --- locations ---

#[test]
fn locations_point_at_the_owning_lines() {
    let at = |d: &Dirs, target: &Target| -> Vec<(PathBuf, Option<usize>)> {
        locations(&d.load(), "flow", target).into_iter().map(|l| (l.file, l.line)).collect()
    };
    let d = overlaid("# x\noverlay:\n  patch:\n    two: {timeout: 1h}\n  insert:\n    - after: two\n      step:\n        name: new\n        prompt: p\n");
    assert_eq!(at(&d, &step("two")), [(d.at(FLOW), Some(4))]);
    assert_eq!(at(&d, &step("new")), [(d.at(FLOW), Some(8))]);
    assert_eq!(at(&d, &step("one")), [(d.at(FLOW), Some(2)), (d.at(GLOBAL_FLOW), Some(3))]);
    assert_eq!(at(&d, &child("group", "x")), [(d.at(FLOW), Some(2)), (d.at(GLOBAL_FLOW), Some(8))]);
    assert_eq!(at(&d, &Target::OnComplete), [(d.at(FLOW), Some(2)), (d.at(GLOBAL_FLOW), Some(1))]);

    let bare = "workflows:\n  - name: flow\n    steps:\n      - {name: own, prompt: x}\n      - one\n";
    let d = dirs(&[HOME[0], HOME[1], (PROJECT, bare)]);
    assert_eq!(at(&d, &step("one")), [(d.at(PROJECT), Some(5)), (d.at(GLOBAL_FLOW), Some(3))]);
    let d = dirs(&[HOME[0], HOME[1], LISTED]);
    assert_eq!(at(&d, &step("two")), [(d.at(GLOBAL_FLOW), Some(4))]);
    // The last good configuration still finds a file that broke since.
    let cfg = d.load();
    d.write(GLOBAL_FLOW, "steps: [\n");
    let got = locations(&cfg, "flow", &step("two"));
    assert_eq!(got, [Location { file: d.at(GLOBAL_FLOW), tier: Tier::Global, line: None }]);
    assert!(load_tracked(&d.env, &d.at("project"), Mode::Load).is_err());
}
