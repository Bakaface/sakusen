#![allow(non_snake_case)]
use conformance::prelude::*;

mod resolution_support;
use resolution_support::*;

const INLINE_TWICE: &str = "  - name: twice\n    steps:\n      - name: s\n        prompt: x\n  - name: twice\n    steps:\n      - name: s\n        prompt: x\n";
const DUPLICATE_D: &str = "workflows:\n  - name: d\n    steps:\n      - name: s\n        prompt: x\n  - name: d\n    steps:\n      - name: s\n        prompt: x\n";
const NAMED_STEP_BODY: &str = "name: a\nsteps:\n  - name: s\n    prompt: x\n";
const BRANCH_CHECKOUT_BODY: &str = "branch: a\ncheckout: b\nsteps:\n  - name: s\n    prompt: x\n";
const GLOBAL_REF_TO_ITSELF: &str =
    "workflows:\n  - name: a\n    steps:\n      - name: s\n        prompt: x\n  - b\n";
const UNKNOWN_STEP: &str = "workflows: workflow \"flow\" references step \"ghost\", which is not defined in the base workflow (define it inline or add it to the same-named global workflow)";
const FLOW_GLOBAL: &str =
    "workflows:\n  - name: flow\n    steps:\n      - name: one\n        prompt: x\n";
const FLOW_GHOST: &str = "workflows:\n  - name: flow\n    steps:\n      - ghost\n";

/// Writes a workflow file into the global workflow directory.
fn res_global_dir_file(h: &H, name: &str, body: &str) {
    h.write_file(
        &format!("{}/sakusen/.sakusen/workflows/{name}", h.home),
        body,
    );
}

#[test]
fn TestRES_List_ProjectListReplacesGlobal() {
    let h = H::new();
    res_write_global_yml(&h, &format!("workflows:\n{}", res_inline("glob-only")));
    h.write_config(&format!(
        "{}workflows:\n{}",
        res_base(&h),
        res_inline("local")
    ));
    h.start_daemon();

    let names = res_names(&res_project_list(&h));
    if names != ["local"] {
        errorf!(h, "names = {names:?}, want only the project's list");
    }
    let out = h.sakusen(&[
        "create",
        "--title",
        "t",
        "--workflow",
        "glob-only",
        "run it",
    ]);
    if out.code == 0 || !out.stderr.contains("unknown workflow \"glob-only\"") {
        errorf!(
            h,
            "code={} stderr={:?}, want an unreferenced global workflow to be unavailable",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestRES_List_ProjectWithNeitherKeepsGlobal() {
    let h = H::new();
    res_global_dir_file(&h, "g-hidden.yml", RES_STEP_BODY);
    res_write_global_yml(
        &h,
        &format!("workflows:\n{}{}", res_inline("zulu"), res_inline("alpha")),
    );
    h.write_config(&res_base(&h));
    h.start_daemon();

    let wfs = res_project_list(&h);
    let names = res_names(&wfs);
    if names != ["zulu", "alpha", "g-hidden"] {
        errorf!(
            h,
            "names = {names:?}, want the global order then its hidden file"
        );
    }
    if !res_bool(&res_find(&h, &wfs, "g-hidden"), "hidden") {
        errorf!(h, "g-hidden lost its hidden status");
    }
}

#[test]
fn TestRES_List_FilesOnlyLosesGlobalAndAreHidden() {
    let h = H::new();
    res_write_global_yml(&h, &format!("workflows:\n{}", res_inline("glob-only")));
    h.write_config(&res_base(&h));
    h.write_file(".sakusen/workflows/own.yml", RES_STEP_BODY);
    h.start_daemon();

    let wfs = res_project_list(&h);
    let names = res_names(&wfs);
    if names != ["own"] {
        errorf!(h, "names = {names:?}, want only the project's file");
    }
    if !res_bool(&res_find(&h, &wfs, "own"), "hidden") {
        errorf!(h, "own should be hidden with no workflows list");
    }
}

#[test]
fn TestRES_Entries_AcceptedShapes() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:
  - by-string
  - name: by-mapping
    steps:
      - name: s
        prompt: x
  - by-key:
      name: overwritten
      steps:
        - name: from-key
          prompt: x
  - empty-body:
",
        res_base(&h)
    ));
    h.write_file(".sakusen/workflows/by-string.yml", RES_STEP_BODY);
    h.write_file(".sakusen/workflows/empty-body.yml", RES_STEP_BODY);
    h.start_daemon();

    let wfs = res_project_list(&h);
    let want = ["by-string", "by-mapping", "by-key", "empty-body"];
    let names = res_names(&wfs);
    if names != want {
        fatalf!(h, "names = {names:?}, want {want:?}");
    }
    let steps = res_step_names(&res_find(&h, &wfs, "by-key"));
    if steps != ["from-key"] {
        errorf!(h, "by-key steps = {steps:?}");
    }
    for name in ["by-string", "empty-body"] {
        if res_bool(&res_find(&h, &wfs, name), "hidden") {
            errorf!(h, "{name} referenced but hidden");
        }
    }
}

#[test]
fn TestRES_Entries_Errors() {
    subtests(
        &[
            (
                "no-name",
                "  - steps:\n      - name: s\n        prompt: x\n",
                "workflows: inline workflow is missing a name",
            ),
            ("blank", "  - \"\"\n", "workflows: empty entry"),
            (
                "sequence",
                "  - [a, b]\n",
                "workflow entry must be a string (ref) or mapping (inline), got ",
            ),
            (
                "duplicate",
                INLINE_TWICE,
                "workflows: duplicate workflow name \"twice\"",
            ),
        ],
        |(_, entries, want)| {
            let h = H::new();
            h.write_file(".sakusen.yml", &format!("workflows:\n{entries}"));
            res_load_fails(&h, want);
        },
    );
}

#[test]
fn TestRES_Files_DiscoveryErrors() {
    subtests(
        &[
            (
                "subdir",
                ".sakusen/workflows/nested/a.yml",
                RES_STEP_BODY,
                "workflows: subdirectories not supported (found \"nested\")",
            ),
            (
                "extension",
                ".sakusen/workflows/a.txt",
                RES_STEP_BODY,
                "workflows: invalid file extension \"a.txt\" (must be .yml or .yaml)",
            ),
            (
                "editor-backup",
                ".sakusen/workflows/a.yml~",
                RES_STEP_BODY,
                "workflows: invalid file extension \"a.yml~\"",
            ),
            (
                "uppercase",
                ".sakusen/workflows/Bad.yml",
                RES_STEP_BODY,
                "workflows: invalid filename \"Bad.yml\" (must be kebab-case: [a-z0-9-]+)",
            ),
            (
                "leading-dash",
                ".sakusen/workflows/-bad.yml",
                RES_STEP_BODY,
                "workflows: invalid filename \"-bad.yml\"",
            ),
            (
                "name-field",
                ".sakusen/workflows/a.yml",
                NAMED_STEP_BODY,
                "file-based workflows must not set `name:` (filename is the name)",
            ),
            (
                "parse",
                ".sakusen/workflows/a.yml",
                "steps: [unterminated\n",
                "parse ",
            ),
        ],
        |(_, path, body, want)| {
            let h = H::new();
            h.write_file(".sakusen.yml", "max_workers: 2\n");
            h.write_file(path, body);
            res_load_fails(&h, want);
        },
    );
}

#[test]
fn TestRES_Files_DuplicateBaseName() {
    let h = H::new();
    h.write_file(".sakusen.yml", "max_workers: 2\n");
    h.write_file(".sakusen/workflows/a.yml", RES_STEP_BODY);
    h.write_file(".sakusen/workflows/a.yaml", RES_STEP_BODY);
    res_load_fails(&h, "workflows: duplicate file-based workflow \"a\"");
}

#[test]
fn TestRES_Files_ValidNamesAndNonDirectory() {
    let h = H::new();
    h.write_file(".sakusen.yml", "max_workers: 2\n");
    h.write_file(".sakusen/workflows/a-1.yaml", RES_STEP_BODY);
    h.write_file(".sakusen/workflows/9lives.yml", RES_STEP_BODY);
    res_load_ok(&h);

    let p = H::new();
    p.write_file(".sakusen.yml", "max_workers: 2\n");
    p.write_file(".sakusen/workflows", "not a directory\n");
    res_load_ok(&p);
}

#[test]
fn TestRES_Refs_LocalFileBeatsGlobal() {
    let h = H::new();
    res_write_global_yml(
        &h,
        "workflows:\n  - name: shared\n    steps:\n      - name: from-global\n        prompt: x\n",
    );
    h.write_config(&format!("{}workflows: [shared]\n", res_base(&h)));
    h.write_file(
        ".sakusen/workflows/shared.yml",
        "steps:\n  - name: from-local\n    prompt: x\n",
    );
    h.start_daemon();

    let steps = res_step_names(&res_find(&h, &res_project_list(&h), "shared"));
    if steps != ["from-local"] {
        errorf!(h, "steps = {steps:?}, want the local file");
    }
}

#[test]
fn TestRES_Refs_ResolvesGlobalIncludingHidden() {
    let h = H::new();
    res_global_dir_file(&h, "g-hidden.yml", RES_STEP_BODY);
    res_write_global_yml(&h, &format!("workflows:\n{}", res_inline("g-inline")));
    h.write_config(&format!(
        "{}workflows: [g-hidden, g-inline]\n",
        res_base(&h)
    ));
    h.start_daemon();

    let wfs = res_project_list(&h);
    let names = res_names(&wfs);
    if names != ["g-hidden", "g-inline"] {
        errorf!(h, "names = {names:?}, want the file's listing order");
    }
    if res_bool(&res_find(&h, &wfs, "g-hidden"), "hidden") {
        errorf!(
            h,
            "a referenced workflow must be active even if hidden globally"
        );
    }
}

#[test]
fn TestRES_Refs_InlineOverrideReplacesWhole() {
    let h = H::new();
    res_write_global_yml(
        &h,
        "workflows:\n  - name: shared\n    description: global text\n    steps:\n      - name: from-global\n        prompt: x\n",
    );
    h.write_config(&format!(
        "{}workflows:\n  - name: shared\n    steps:\n      - name: from-project\n        prompt: y\n",
        res_base(&h)
    ));
    h.start_daemon();

    let wf = res_find(&h, &res_project_list(&h), "shared");
    let steps = res_step_names(&wf);
    if steps != ["from-project"] {
        errorf!(h, "steps = {steps:?}");
    }
    let description = &wf["description"];
    if !description.is_null() && description.as_str() != Some("") {
        errorf!(
            h,
            "description = {description} merged from the global definition"
        );
    }
}

#[test]
fn TestRES_Refs_Errors() {
    subtests(
        &[
            (
                "unresolved",
                "",
                "workflows: [ghost]\n",
                "",
                "workflows: referenced workflow \"ghost\" has no file at .sakusen/workflows/ghost.yml and is not defined in the global config",
            ),
            (
                "collision",
                "",
                "workflows:\n  - name: both\n    steps:\n      - name: s\n        prompt: x\n",
                ".sakusen/workflows/both.yml",
                "workflows: inline workflow \"both\" collides with file at .sakusen/workflows/both.yml — define it in one place only",
            ),
            (
                "global-does-not-see-itself",
                GLOBAL_REF_TO_ITSELF,
                "",
                "",
                "referenced workflow \"b\"",
            ),
        ],
        |(_, global, project, file, want)| {
            let h = H::new();
            if !global.is_empty() {
                res_write_global_yml(&h, global);
            }
            if !project.is_empty() {
                h.write_file(".sakusen.yml", project);
            }
            if !file.is_empty() {
                h.write_file(file, RES_STEP_BODY);
            }
            res_load_fails(&h, want);
        },
    );
}

#[test]
fn TestRES_Hidden_AppendedAlphabeticallyAndMarked() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:\n{}",
        res_base(&h),
        res_inline("listed")
    ));
    h.write_file(".sakusen/workflows/zed.yml", RES_STEP_BODY);
    h.write_file(".sakusen/workflows/abe.yml", RES_STEP_BODY);
    h.start_daemon();

    let wfs = res_project_list(&h);
    let names = res_names(&wfs);
    if names != ["listed", "abe", "zed"] {
        errorf!(h, "names = {names:?}");
    }
    for (name, want) in [("listed", false), ("abe", true), ("zed", true)] {
        let got = res_bool(&res_find(&h, &wfs, name), "hidden");
        if got != want {
            errorf!(h, "{name} hidden = {got}, want {want}");
        }
    }
}

#[test]
fn TestRES_Hidden_RunnableByNameNeverImplicit() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:\n{}",
        res_base(&h),
        res_inline("listed")
    ));
    h.write_file(
        ".sakusen/workflows/aaa.yml",
        "steps:\n  - name: hidden-step\n    prompt: x\n",
    );
    h.start_daemon();

    res_create(&h, &["--workflow", "aaa", "run hidden"]);
    res_wait_status(&h, 1, "completed");
    if h.captured_prompt(1, "hidden-step").is_empty() {
        errorf!(h, "the hidden workflow's step did not run");
    }
    res_create(&h, &["implicit"]);
    res_wait_status(&h, 2, "completed");
    if h.captured_prompt(2, "s").is_empty() {
        errorf!(h, "the implicit default did not use the listed workflow");
    }
}

#[test]
fn TestRES_StepRefs_ReferenceDropReorderAdd() {
    let h = H::new();
    res_write_global_yml(
        &h,
        "workflows:
  - name: flow
    steps:
      - name: one
        prompt: global one
      - name: two
        prompt: global two
      - name: three
        prompt: global three
",
    );
    h.write_config(&format!(
        "{}workflows:
  - name: flow
    steps:
      - three
      - name: extra
        prompt: added
      - one
",
        res_base(&h)
    ));
    h.hook("three", "true");
    h.start_daemon();

    let steps = res_step_names(&res_find(&h, &res_project_list(&h), "flow"));
    if steps != ["three", "extra", "one"] {
        errorf!(h, "steps = {steps:?}");
    }
    res_create(&h, &["--workflow", "flow", "go"]);
    res_wait_status(&h, 1, "completed");
    let got = h.captured_prompt(1, "three");
    if !got.contains("global three") {
        errorf!(h, "referenced step prompt = {got:?}");
    }
}

#[test]
fn TestRES_StepRefs_InlineNamedLikeBaseReplacesWhole() {
    let h = H::new();
    res_write_global_yml(
        &h,
        "workflows:
  - name: flow
    steps:
      - name: one
        description: base description
        prompt: global one
",
    );
    h.write_config(&format!(
        "{}workflows:
  - name: flow
    steps:
      - name: one
        prompt: local one
",
        res_base(&h)
    ));
    h.start_daemon();

    let wf = res_find(&h, &res_project_list(&h), "flow");
    let description = res_str(&wf["steps"][0], "description");
    if !description.is_empty() {
        errorf!(h, "description = {description:?} merged from the base step");
    }
    res_create(&h, &["--workflow", "flow", "go"]);
    res_wait_status(&h, 1, "completed");
    let got = h.captured_prompt(1, "one");
    if !got.contains("local one") {
        errorf!(h, "prompt = {got:?}");
    }
}

#[test]
fn TestRES_StepRefs_AppliesToFiles() {
    let h = H::new();
    res_write_global_yml(
        &h,
        "workflows:\n  - name: listed-file\n    steps:\n      - name: one\n        prompt: x\n  - name: hidden-file\n    steps:\n      - name: one\n        prompt: x\n",
    );
    h.write_config(&format!("{}workflows: [listed-file]\n", res_base(&h)));
    h.write_file(".sakusen/workflows/listed-file.yml", "steps:\n  - one\n");
    h.write_file(".sakusen/workflows/hidden-file.yml", "steps:\n  - one\n");
    h.start_daemon();

    let wfs = res_project_list(&h);
    for name in ["listed-file", "hidden-file"] {
        let steps = res_step_names(&res_find(&h, &wfs, name));
        if steps != ["one"] {
            errorf!(h, "{name} steps = {steps:?}");
        }
    }
}

#[test]
fn TestRES_StepRefs_Errors() {
    subtests(
        &[
            ("unknown-step", FLOW_GLOBAL, FLOW_GHOST, UNKNOWN_STEP),
            ("no-base", "", FLOW_GHOST, UNKNOWN_STEP),
            (
                "in-global-tier",
                FLOW_GHOST,
                "max_workers: 2\n",
                UNKNOWN_STEP,
            ),
            (
                "duplicate-step",
                FLOW_GLOBAL,
                "workflows:\n  - name: flow\n    steps:\n      - one\n      - one\n",
                "workflows: workflow \"flow\" has a duplicate step \"one\"",
            ),
        ],
        |(_, global, project, want)| {
            let h = H::new();
            if !global.is_empty() {
                res_write_global_yml(&h, global);
            }
            h.write_file(".sakusen.yml", project);
            res_load_fails(&h, want);
        },
    );
}

#[test]
fn TestRES_Tracks_RegisterHiddenSorted() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:\n{}",
        res_base(&h),
        res_inline("listed")
    ));
    h.write_file(".sakusen/tracks/zeta/workflows/run.yml", RES_STEP_BODY);
    h.write_file(".sakusen/tracks/alpha/workflows/b.yml", RES_STEP_BODY);
    h.write_file(".sakusen/tracks/alpha/workflows/a.yml", RES_STEP_BODY);
    h.write_file(".sakusen/tracks/stray.txt", "skipped\n");
    h.write_file(
        &format!("{}/.sakusen/tracks/homey/workflows/go.yml", h.home),
        RES_STEP_BODY,
    );
    h.start_daemon();

    let wfs = res_project_list(&h);
    let want = ["listed", "alpha:a", "alpha:b", "zeta:run"];
    let names = res_names(&wfs);
    if names[..want.len().min(names.len())] != want || !names.iter().any(|n| n == "homey:go") {
        errorf!(
            h,
            "names = {names:?}, want {want:?} from the project and homey:go from the home directory"
        );
    }
    for name in ["alpha:a", "alpha:b", "zeta:run", "homey:go"] {
        if !res_bool(&res_find(&h, &wfs, name), "hidden") {
            errorf!(h, "{name} not hidden");
        }
    }

    res_create(&h, &["--workflow", "alpha:a", "namespaced"]);
    res_wait_status(&h, 1, "completed");
    let got = res_str(&h.task(1), "workflow");
    if got != "alpha:a" {
        errorf!(h, "workflow = {got:?}");
    }
}

#[test]
fn TestRES_Tracks_ProjectShadowsGlobal() {
    let h = H::new();
    h.write_config(&res_base(&h));
    h.write_file(
        ".sakusen/tracks/tr/workflows/run.yml",
        "steps:\n  - name: from-project\n    prompt: x\n",
    );
    h.write_file(
        &format!("{}/.sakusen/tracks/tr/workflows/run.yml", h.home),
        "steps:\n  - name: from-home\n    prompt: x\n",
    );
    h.start_daemon();

    let steps = res_step_names(&res_find(&h, &res_project_list(&h), "tr:run"));
    if steps != ["from-project"] {
        errorf!(h, "steps = {steps:?}");
    }
}

#[test]
fn TestRES_Tracks_Errors() {
    subtests(
        &[
            (
                "bad-dir",
                "max_workers: 2\n",
                ".sakusen/tracks/Bad_Dir/workflows/a.yml",
                RES_STEP_BODY,
                "tracks: invalid track directory name \"Bad_Dir\" (must be kebab-case)",
            ),
            (
                "file-rules",
                "max_workers: 2\n",
                ".sakusen/tracks/tr/workflows/Bad.yml",
                RES_STEP_BODY,
                "invalid filename \"Bad.yml\"",
            ),
            (
                "collision",
                "workflows:\n  - name: \"tr:run\"\n    steps:\n      - name: s\n        prompt: x\n",
                ".sakusen/tracks/tr/workflows/run.yml",
                RES_STEP_BODY,
                "tracks: workflow \"tr:run\" collides with an existing workflow",
            ),
            (
                "validated-like-others",
                "max_workers: 2\n",
                ".sakusen/tracks/tr/workflows/run.yml",
                BRANCH_CHECKOUT_BODY,
                "workflow \"tr:run\": cannot set both branch and checkout",
            ),
        ],
        |(_, project, path, body, want)| {
            let h = H::new();
            h.write_file(".sakusen.yml", project);
            h.write_file(path, body);
            res_load_fails(&h, want);
        },
    );
}

#[test]
fn TestRES_Default_BuiltinWorkflow() {
    let h = H::new();
    h.write_config(&res_base(&h));
    h.start_daemon();

    let wfs = res_project_list(&h);
    let names = res_names(&wfs);
    if names != ["default"] {
        fatalf!(h, "names = {names:?}, want the built-in");
    }
    let step = &wfs[0]["steps"][0];
    if step["name"].as_str() != Some("implementing") {
        errorf!(h, "built-in step = {step}");
    }

    // The strict lookup used to run a task finds nothing for an empty name here.
    res_create(&h, &["no workflows"]);
    res_wait_status(&h, 1, "failed");
    let calls = h.stub_calls("step");
    if !calls.is_empty() {
        errorf!(h, "stub calls = {calls:?}, want none");
    }
}

#[test]
fn TestRES_Default_FirstNonHiddenAndAllHidden() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:\n  - name: first\n    steps:\n      - name: first-step\n        prompt: x\n{}",
        res_base(&h),
        res_inline("second")
    ));
    h.start_daemon();
    res_create(&h, &["implicit"]);
    res_wait_status(&h, 1, "completed");
    if h.captured_prompt(1, "first-step").is_empty() {
        errorf!(h, "the first listed workflow did not run");
    }

    let p = H::new();
    p.write_config(&res_base(&p));
    p.write_file(
        ".sakusen/workflows/only-hidden.yml",
        "steps:\n  - name: hidden-step\n    prompt: x\n",
    );
    p.start_daemon();
    let out = p.sakusen(&["create", "--title", "t", "only hidden exists"]);
    if out.code != 0 {
        fatalf!(p, "create: {}", out.stderr);
    }
    res_wait_status(&p, 1, "failed");
    let calls = p.stub_calls("step");
    if !calls.is_empty() {
        errorf!(
            p,
            "a hidden workflow ran as the implicit default: {calls:?}"
        );
    }
}

#[test]
fn TestRES_Level_WorkflowOnCompleteWins() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:
  - name: stay
    on_complete: none
    steps:
      - name: implementing
        prompt: x
",
        res_base(&h).replacen("on_complete: none", "on_complete: merge", 1)
    ));
    h.hook("implementing", "echo kept > kept.txt");
    h.start_daemon();

    res_create(&h, &["--workflow", "stay", "no merge"]);
    res_wait_status(&h, 1, "completed");
    if h.git(&["show", "main:kept.txt"]).code == 0 {
        errorf!(
            h,
            "workflow on_complete none was overridden by the top-level merge"
        );
    }
}

#[test]
fn TestRES_Level_AdoptedGlobalWorkflowKeepsOnComplete() {
    let h = H::new();
    res_write_global_yml(
        &h,
        "workflows:\n  - name: glob\n    on_complete: none\n    steps:\n      - name: implementing\n        prompt: x\n",
    );
    h.write_config(&format!(
        "{}workflows: [glob]\n",
        res_base(&h).replacen("on_complete: none", "on_complete: merge", 1)
    ));
    h.hook("implementing", "echo kept > kept.txt");
    h.start_daemon();

    res_create(&h, &["--workflow", "glob", "no merge"]);
    res_wait_status(&h, 1, "completed");
    if h.git(&["show", "main:kept.txt"]).code == 0 {
        errorf!(h, "the adopted workflow's on_complete was overridden");
    }
}

#[test]
fn TestRES_Level_WorkflowSetupOverridesTopLevel() {
    let h = H::new();
    let top = format!("{}/top-ran", h.root);
    let own = format!("{}/own-ran", h.root);
    h.write_config(&format!(
        "{}worktree-setup-commands:
  - \"touch {top}\"
worktree-sync-paths:
  copy: [top.txt]
workflows:
  - name: own
    worktree-setup-commands:
      - \"touch {own}\"
    worktree-sync-paths:
      copy: [own.txt]
    steps:
      - name: implementing
        prompt: x
  - name: plain
    steps:
      - name: other
        prompt: y
",
        res_base(&h)
    ));
    h.write_file("top.txt", "t\n");
    h.write_file("own.txt", "o\n");
    let listing = format!("{}/listing", h.root);
    h.hook("implementing", &format!("ls -a > {listing:?}"));
    let other_listing = format!("{}/other-listing", h.root);
    h.hook("other", &format!("ls -a > {other_listing:?}"));
    h.start_daemon();

    res_create(&h, &["--workflow", "own", "own level"]);
    res_wait_status(&h, 1, "completed");
    if !res_exists(&own) || res_exists(&top) {
        errorf!(
            h,
            "own ran={} top ran={}, want only the workflow's commands",
            res_exists(&own),
            res_exists(&top)
        );
    }
    let got = res_read_file(&h, &listing);
    if !got.contains("own.txt") || got.contains("top.txt") {
        errorf!(
            h,
            "listing = {got:?}, want the workflow's sync paths in place of the top-level ones"
        );
    }

    res_create(&h, &["--workflow", "plain", "top level"]);
    res_wait_status(&h, 2, "completed");
    if !res_exists(&top) {
        errorf!(
            h,
            "a workflow without its own commands did not use the top-level list"
        );
    }
    let got = res_read_file(&h, &other_listing);
    if !got.contains("top.txt") {
        errorf!(h, "listing = {got:?}, want the top-level sync paths");
    }
}

#[test]
fn TestRES_Choice_UnknownWorkflowRejected() {
    let h = H::new();
    h.write_config(&format!("{}{RES_SIMPLE}", res_base(&h)));
    h.start_daemon();
    let out = h.sakusen(&["create", "--title", "t", "--workflow", "ghost", "nope"]);
    let want = format!(
        "unknown workflow \"ghost\" for project {} (check the `workflows:` list in .sakusen.yml)",
        h.project_dir
    );
    if out.code == 0 || !out.stderr.contains(&want) {
        errorf!(
            h,
            "code={} stderr={:?}, want {want:?}",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestRES_Choice_TrackWorkflowThenExplicit() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:\n{}{}",
        res_base(&h),
        res_inline("listed"),
        res_inline("explicit")
    ));
    h.write_file(".sakusen/tracks/tr/workflows/run.yml", RES_STEP_BODY);
    h.start_daemon();

    h.must_sakusen(&["tracks", "create", "tr", "--workflow", "tr:run"]);
    res_create(&h, &["--track", "tr", "from track"]);
    let got = res_str(&h.task(1), "workflow");
    if got != "tr:run" {
        errorf!(h, "workflow = {got:?}, want the track's");
    }
    res_create(
        &h,
        &["--track", "tr", "--workflow", "explicit", "explicit wins"],
    );
    let got = res_str(&h.task(2), "workflow");
    if got != "explicit" {
        errorf!(h, "workflow = {got:?}, want the explicit request");
    }
}

#[test]
fn TestRES_Choice_TrackWithUnknownWorkflowRejected() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:\n{}",
        res_base(&h),
        res_inline("listed")
    ));
    h.write_file(".sakusen/workflows/transient.yml", RES_STEP_BODY);
    h.start_daemon();

    h.must_sakusen(&["tracks", "create", "tr", "--workflow", "transient"]);
    let path = format!("{}/.sakusen/workflows/transient.yml", h.project_dir);
    if let Err(e) = std::fs::remove_file(&path) {
        fatalf!(h, "remove: {e}");
    }
    h.eventually(
        RES_CONFIG_WAIT,
        "the removed workflow stops resolving",
        || {
            let out = h.sakusen(&["create", "--title", "t", "--track", "tr", "orphaned"]);
            out.code != 0
                && out
                    .stderr
                    .contains("track \"tr\" references unknown workflow \"transient\"")
        },
    );
}

#[test]
fn TestRES_Pins_AppliedAtCreation() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:
  - name: pinned
    input: \"  pinned input  \"
    branch: \"pin/{{{{task_id}}}}\"
    target: pinned-target
    workdir: sub
    steps:
      - name: implementing
        prompt: x
",
        res_base(&h)
    ));
    h.write_file("sub/keep.txt", "x\n");
    h.must_git(&["add", "sub"]);
    h.must_git(&["commit", "-m", "sub"]);
    h.must_git(&["branch", "pinned-target"]);
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "t", "--workflow", "pinned", ""]);
    res_wait_status(&h, 1, "completed");
    let task = h.task(1);
    let got = res_str(&task, "input");
    if got != "pinned input" {
        errorf!(h, "input = {got:?}, want the trimmed pin");
    }
    let got = res_str(&task, "branch");
    if got != "pin/1" {
        errorf!(h, "branch = {got:?}, want the pin");
    }
    let got = res_str(&task, "target_branch");
    if got != "pinned-target" {
        errorf!(h, "target_branch = {got:?}, want the pin");
    }
    let got = res_str(&task, "workdir");
    if got != "sub" {
        errorf!(h, "workdir = {got:?}, want the pin");
    }
}

#[test]
fn TestRES_Pins_RequestBeatsPinAndBranchPairIgnored() {
    let h = H::new();
    h.must_git(&["branch", "pinned-co"]);
    h.write_config(&format!(
        "{}workflows:
  - name: pinned
    checkout: pinned-co
    steps:
      - name: implementing
        prompt: x
",
        res_base(&h)
    ));
    h.start_daemon();

    res_create(
        &h,
        &[
            "--workflow",
            "pinned",
            "--branch",
            "req/{{task_id}}",
            "explicit branch",
        ],
    );
    res_wait_status(&h, 1, "completed");
    let got = res_str(&h.task(1), "branch");
    if got != "req/1" {
        errorf!(
            h,
            "branch = {got:?}, want the explicit branch with the checkout pin ignored"
        );
    }
}

#[test]
fn TestRES_Pins_EmptyInputRules() {
    let h = H::new();
    h.write_config(&format!("{}{RES_SIMPLE}", res_base(&h)));
    h.start_daemon();
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"title": "t", "input": "", "workflow": "simple", "project_path": h.project_dir}),
    );
    if !is_err || !text.contains("input cannot be empty") {
        errorf!(h, "isErr={is_err} text={text:?}");
    }
}

#[test]
fn TestRES_Pins_WorktreeFalseRunsInRootWithoutBranch() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:
  - name: rooted
    worktree: false
    steps:
      - name: implementing
        prompt: x
",
        res_base(&h).replacen("on_complete: none", "on_complete: merge", 1)
    ));
    let cwd = format!("{}/cwd", h.root);
    h.hook("implementing", &format!("pwd -P > {cwd:?}"));
    h.start_daemon();

    res_create(&h, &["--workflow", "rooted", "in root"]);
    res_wait_status(&h, 1, "completed");
    let got = res_read_file(&h, &cwd);
    if got.trim() != h.project_dir {
        errorf!(h, "cwd = {got:?}, want the project root");
    }
    let got = res_str(&h.task(1), "branch");
    if !got.is_empty() {
        errorf!(h, "branch = {got:?}, want none");
    }
}

#[test]
fn TestRES_Pins_ExplicitWorkdirMustStayInside() {
    let h = H::new();
    h.write_config(&format!("{}{RES_SIMPLE}", res_base(&h)));
    h.start_daemon();
    for dir in ["/etc", "../out"] {
        if h.sakusen(&["create", "--title", "t", "--workdir", dir, "escape"])
            .code
            == 0
        {
            errorf!(h, "workdir {dir:?} was accepted");
        }
    }
}

#[test]
fn TestRES_PinRules_Errors() {
    subtests(
        &[
            (
                "branch-and-checkout",
                "    branch: a\n    checkout: b\n",
                "workflow \"w\": cannot set both branch and checkout",
            ),
            (
                "branch-no-worktree",
                "    worktree: false\n    branch: a\n",
                "workflow \"w\": branch/checkout/target cannot be set when worktree: false",
            ),
            (
                "checkout-no-worktree",
                "    worktree: false\n    checkout: a\n",
                "workflow \"w\": branch/checkout/target cannot be set when worktree: false",
            ),
            (
                "target-no-worktree",
                "    worktree: false\n    target: a\n",
                "workflow \"w\": branch/checkout/target cannot be set when worktree: false",
            ),
            (
                "workdir-absolute",
                "    workdir: /etc\n",
                "workflow \"w\": workdir \"/etc\" must be a relative path inside the checkout",
            ),
            (
                "workdir-escape",
                "    workdir: ../out\n",
                "workflow \"w\": workdir \"../out\" must be a relative path inside the checkout",
            ),
        ],
        |(_, pins, want)| {
            let h = H::new();
            h.write_file(
                ".sakusen.yml",
                &format!("workflows:\n  - name: w\n{pins}    steps:\n      - name: s\n        prompt: x\n"),
            );
            res_load_fails(&h, want);
        },
    );
}

#[test]
fn TestRES_FullyPinned_ReportedPerWorkflow() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:
  - name: no-worktree
    input: i
    worktree: false
    steps: [{{name: s, prompt: x}}]
  - name: branch-target
    input: i
    worktree: true
    branch: b
    target: main
    steps: [{{name: s, prompt: x}}]
  - name: checkout-target
    input: i
    worktree: true
    checkout: c
    target: main
    steps: [{{name: s, prompt: x}}]
  - name: no-target
    input: i
    worktree: true
    branch: b
    steps: [{{name: s, prompt: x}}]
  - name: no-input
    worktree: false
    steps: [{{name: s, prompt: x}}]
  - name: no-worktree-key
    input: i
    branch: b
    target: main
    steps: [{{name: s, prompt: x}}]
  - name: description-only
    description: d
    workdir: sub
    steps: [{{name: s, prompt: x}}]
",
        res_base(&h)
    ));
    h.start_daemon();

    let wfs = res_project_list(&h);
    for (name, full) in [
        ("no-worktree", true),
        ("branch-target", true),
        ("checkout-target", true),
        ("no-target", false),
        ("no-input", false),
        ("no-worktree-key", false),
        ("description-only", false),
    ] {
        let got = res_bool(&res_find(&h, &wfs, name), "fully_spec");
        if got != full {
            errorf!(h, "{name} fully_spec = {got}, want {full}");
        }
    }
}

#[test]
fn TestRES_Includes_ProjectBeatsHomeAndTrailingNewline() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:
  - name: w
    steps:
      - name: implementing
        prompt: \"[{{{{prompt.shared}}}}][{{{{prompt.only-home}}}}]\"
",
        res_base(&h)
    ));
    h.write_file(".sakusen/prompts/shared.md", "from project  \n\n");
    h.write_file(
        &format!("{}/.sakusen/prompts/shared.md", h.home),
        "from home\n",
    );
    h.write_file(
        &format!("{}/.sakusen/prompts/only-home.md", h.home),
        "home only\n",
    );
    h.start_daemon();

    res_create(&h, &["--workflow", "w", "includes"]);
    res_wait_status(&h, 1, "completed");
    let got = h.captured_prompt(1, "implementing");
    if !got.contains("[from project  \n][home only]") {
        errorf!(
            h,
            "prompt = {got:?}, want the project file first with one trailing newline stripped"
        );
    }
}

#[test]
fn TestRES_Includes_LoadErrors() {
    subtests(
        &[
            (
                "bad-name",
                "{{prompt.bad name}}",
                "",
                "",
                "invalid prompt include name \"bad name\" in {{prompt.bad name}} (letters, digits, dashes and underscores only)",
            ),
            (
                "missing",
                "{{prompt.absent}}",
                "",
                "",
                "prompt include {{prompt.absent}} not found (searched: ",
            ),
            (
                "nested",
                "{{prompt.outer}}",
                "outer",
                "{{prompt.inner}}",
                "prompt include \"outer\": included files must not contain {{prompt.*}} placeholders (includes are one level deep)",
            ),
            (
                "unterminated",
                "{{prompt.open",
                "",
                "",
                "malformed prompt include near \"{{prompt.\"",
            ),
        ],
        |(_, prompt, file, body, want)| {
            let h = H::new();
            h.write_file(
                ".sakusen.yml",
                &format!("workflows:\n  - name: w\n    steps:\n      - name: s\n        prompt: {prompt:?}\n"),
            );
            if !file.is_empty() {
                h.write_file(&format!(".sakusen/prompts/{file}.md"), body);
            }
            res_load_fails(&h, want);
            let stderr = h.sakusen(&["version"]).stderr;
            for part in ["w", "s", "prompt"] {
                if !stderr.contains(part) {
                    errorf!(h, "stderr {stderr:?} does not name {part}");
                }
            }
        },
    );
}

#[test]
fn TestRES_Includes_CheckedAcrossPromptFields() {
    subtests(
        &[
            (
                "merge-conflicts",
                "merge_conflicts:\n  prompt: \"{{prompt.absent}}\"\n",
            ),
            (
                "summarizer-prompt",
                "workflows:\n  - name: w\n    summarizer_prompt: \"{{prompt.absent}}\"\n    steps:\n      - name: s\n        prompt: x\n",
            ),
            (
                "summarization",
                "workflows:\n  - name: w\n    steps:\n      - name: s\n        prompt: x\n        summarization_prompt: \"{{prompt.absent}}\"\n",
            ),
            (
                "parallel-branch",
                "workflows:\n  - name: w\n    steps:\n      - name: p\n        parallel:\n          branches:\n            - name: b\n              prompt: \"{{prompt.absent}}\"\n",
            ),
            (
                "parallel-summarized",
                "workflows:\n  - name: w\n    steps:\n      - name: p\n        parallel:\n          branches:\n            - name: b\n              prompt: x\n              summarization_prompt: \"{{prompt.absent}}\"\n",
            ),
        ],
        |(_, body)| {
            let h = H::new();
            h.write_file(".sakusen.yml", body);
            res_load_fails(&h, "{{prompt.absent}} not found");
        },
    );
}

#[test]
fn TestRES_Includes_EditAfterCreationDoesNotReachTask() {
    let h = H::new();
    h.write_config(&res_parked_config(
        &h,
        &res_workflow_two("{{prompt.shared}}"),
    ));
    h.write_file(".sakusen/prompts/shared.md", "original passage\n");
    res_park_task(&h);

    h.write_file(".sakusen/prompts/shared.md", "edited passage\n");
    res_start_parked(&h);
    let got = h.captured_prompt(1, "work");
    if !got.contains("original passage") {
        errorf!(h, "prompt = {got:?}, want the passage expanded at creation");
    }
}

#[test]
fn TestRES_Load_InvalidGlobalWorkflowFailsEveryProject() {
    let h = H::new();
    res_write_global_yml(
        &h,
        "workflows:\n  - name: broken\n    branch: a\n    checkout: b\n    steps:\n      - name: s\n        prompt: x\n",
    );
    h.write_file(
        ".sakusen.yml",
        &format!("workflows:\n{}", res_inline("fine")),
    );
    res_load_fails(
        &h,
        "workflow \"broken\": cannot set both branch and checkout",
    );
}

#[test]
fn TestRES_Load_ToleratesUnknownKeysAndBadEnums() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        "not_a_real_key: 1\non_complete: sideways\ndefault_priority: extreme\ntmux_nested_attach_behavior: maybe\n",
    );
    res_load_ok(&h);
}

#[test]
fn TestRES_Load_OnlyFirstErrorAndPinBeforeRoutines() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        "workflows:
  - name: w
    branch: a
    checkout: b
    steps:
      - name: s
        prompt: \"{{prompt.absent}}\"
routines:
  - name: r
    workflow: ghost
",
    );
    let out = h.sakusen(&["version"]);
    if out.code == 0
        || !out
            .stderr
            .contains("workflow \"w\": cannot set both branch and checkout")
    {
        errorf!(
            h,
            "code={} stderr={:?}, want the pin error",
            out.code,
            out.stderr
        );
    }
    if out.stderr.contains("not found") || out.stderr.contains("ghost") {
        errorf!(h, "stderr {:?} reports a later error", out.stderr);
    }
}

#[test]
fn TestRES_Load_CrossTierReferencesAllowed() {
    let h = H::new();
    res_write_global_yml(
        &h,
        "workflows:\n  - name: glob\n    agent: defined-in-project\n    steps:\n      - name: s\n        prompt: x\n",
    );
    h.write_file(
        ".sakusen.yml",
        &format!(
            "agents:\n  defined-in-project: {{mode: headless, command: {:?}}}\nworkflows: [glob]\n",
            h.stub_path
        ),
    );
    res_load_ok(&h);
}

#[test]
fn TestRES_Load_WorkflowErrorPrefixed() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        "workflows:
  - name: w
    on_complete: sideways
    steps:
      - name: s
        prompt: x
",
    );
    res_load_fails(&h, "workflow \"w\": ");
}

#[test]
fn TestRES_Validate_NoArgUsesCwdOnly() {
    let h = H::new();
    h.write_file(".sakusen.yml", "max_workers: 2\n");
    let sub = format!("{}/sub", h.project_dir);
    h.write_file(&format!("{sub}/keep.txt"), "x\n");

    let out = h.sakusen_in(&sub, &["validate"]);
    let want = format!("no .sakusen.yml found in {sub} — pass a path explicitly");
    if out.code == 0 || !out.stderr.contains(&want) {
        errorf!(h, "code={} stderr={:?}", out.code, out.stderr);
    }
    let stdout = res_validate_ok(&h, &[]);
    if !stdout.contains(".sakusen.yml is valid") {
        errorf!(h, "stdout = {stdout:?}");
    }
}

#[test]
fn TestRES_Validate_ExplicitPath() {
    let h = H::new();
    let missing = format!("{}/absent.yml", h.root);
    let out = h.sakusen(&["validate", &missing]);
    if out.code == 0
        || !out
            .stderr
            .contains(&format!("config file not found: {missing}"))
    {
        errorf!(h, "code={} stderr={:?}", out.code, out.stderr);
    }
    let file = format!("{}/standalone.yml", h.root);
    h.write_file(&file, "max_workers: 2\n");
    let stdout = res_validate_ok(&h, &[&file]);
    if !stdout.contains(&format!("{file} is valid")) {
        errorf!(h, "stdout = {stdout:?}");
    }

    let bad = format!("{}/bad.yml", h.root);
    h.write_file(&bad, "on_complete: sideways\n");
    let out = h.sakusen(&["validate", &bad]);
    if out.code == 0 || !out.stderr.contains(&format!("{bad}: ")) {
        errorf!(
            h,
            "code={} stderr={:?}, want a failure prefixed with the path",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestRES_Validate_RunsDespiteBrokenMergedConfig() {
    let h = H::new();
    h.write_file(".sakusen.yml", "poll_interval: bogus\n");
    let elsewhere = format!("{}/elsewhere.yml", h.root);
    h.write_file(&elsewhere, "max_workers: 2\n");
    let stdout = res_validate_ok(&h, &[&elsewhere]);
    if !stdout.contains("is valid") {
        errorf!(h, "stdout = {stdout:?}");
    }
}

#[test]
fn TestRES_FileOnly_ParseAndEnumErrors() {
    subtests(
        &[
            ("unknown-key", "not_a_real_key: 1\n", "parse yaml: "),
            ("bad-yaml", "max_workers: [not\n", "parse yaml: "),
            (
                "on-complete",
                "on_complete: sideways\n",
                "on_complete: invalid value \"sideways\" (must be \"commit\", \"merge\", or \"none\")",
            ),
            (
                "nested",
                "tmux_nested_attach_behavior: maybe\n",
                "tmux_nested_attach_behavior: invalid value \"maybe\" (must be \"switch\" or \"nest\")",
            ),
            (
                "priority",
                "default_priority: extreme\n",
                "default_priority: invalid value \"extreme\" (must be \"low\", \"medium\", \"high\", or \"urgent\")",
            ),
            (
                "limits",
                "tmux:\n  max_live_sessions: -1\n",
                "invalid tmux.max_live_sessions -1",
            ),
            (
                "duplicate-workflow",
                DUPLICATE_D,
                "workflows: duplicate workflow name \"d\"",
            ),
            (
                "duplicate-step",
                "workflows:\n  - name: w\n    steps:\n      - name: s\n        prompt: x\n      - name: s\n        prompt: y\n",
                "workflow \"w\": duplicate step name \"s\"",
            ),
            (
                "parallel-shares-namespace",
                "workflows:\n  - name: w\n    steps:\n      - name: s\n        prompt: x\n      - name: p\n        parallel:\n          branches:\n            - name: s\n              prompt: y\n",
                "workflow \"w\": duplicate step name \"s\"",
            ),
            (
                "prompt-include",
                "workflows:\n  - name: w\n    steps:\n      - name: s\n        prompt: \"{{prompt.absent}}\"\n",
                "{{prompt.absent}} not found",
            ),
        ],
        |(_, body, want)| {
            let h = H::new();
            h.write_file(".sakusen.yml", body);
            res_validate_fails(&h, want, &["--file-only"]);
        },
    );
}

#[test]
fn TestRES_FileOnly_AgentRefsNotResolved() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        "default_agent: ghost\nworkflows:\n  - name: w\n    agent: ghost\n    steps:\n      - name: s\n        prompt: x\n",
    );
    res_validate_ok(&h, &["--file-only"]);
    res_validate_fails(&h, "ghost", &[]);
}

#[test]
fn TestRES_FileOnly_GlobalIsOnlyAReferencePool() {
    let h = H::new();
    res_write_global_yml(&h, &format!("workflows:\n{}", res_inline("glob")));
    h.write_file(".sakusen.yml", "workflows: [glob]\n");
    res_validate_ok(&h, &["--file-only"]);

    res_write_global_yml(&h, "max_workers: [not\n");
    h.write_file(".sakusen.yml", "max_workers: 2\n");
    res_validate_ok(&h, &["--file-only"]);
}

#[test]
fn TestRES_FileOnly_GlobalFileIsNotItsOwnPool() {
    let h = H::new();
    let global = format!("{}/sakusen/config.yml", h.home);
    res_write_global_yml(&h, &format!("workflows:\n{}  - a-ref\n", res_inline("a")));
    res_validate_fails(
        &h,
        "referenced workflow \"a-ref\"",
        &["--file-only", &global],
    );
}

#[test]
fn TestRES_FileOnly_PromptsCheckedBesideFile() {
    let h = H::new();
    let dir = format!("{}/standalone", h.root);
    let file = format!("{dir}/conf.yml");
    h.write_file(
        &file,
        "workflows:\n  - name: w\n    steps:\n      - name: s\n        prompt: \"{{prompt.local}}\"\n",
    );
    h.write_file(
        &format!("{dir}/.sakusen/prompts/local.md"),
        "beside the file\n",
    );
    res_validate_ok(&h, &["--file-only", &file]);
}

#[test]
fn TestRES_Merged_UnresolvedAgentFailsOnlyMerged() {
    let h = H::new();
    h.write_file(".sakusen.yml", "agent_aliases:\n  fast: ghost\n");
    res_validate_ok(&h, &["--file-only"]);
    res_validate_fails(&h, "ghost", &[]);
}

#[test]
fn TestRES_Merged_MalformedGlobalLabelled() {
    let h = H::new();
    res_write_global_yml(&h, "max_workers: [not\n");
    h.write_file(".sakusen.yml", "max_workers: 2\n");
    res_validate_fails(&h, "global config ", &[]);
    res_validate_ok(&h, &["--file-only"]);
}

#[test]
fn TestRES_Merged_FileLocalErrorSameInBothModes() {
    let h = H::new();
    h.write_file(".sakusen.yml", "on_complete: sideways\n");
    let merged = h.sakusen(&["validate"]);
    let file_only = h.sakusen(&["validate", "--file-only"]);
    if merged.code == 0 || file_only.code == 0 || merged.stderr != file_only.stderr {
        errorf!(
            h,
            "merged ({}) {:?} vs file-only ({}) {:?}",
            merged.code,
            merged.stderr,
            file_only.code,
            file_only.stderr
        );
    }
    if merged.stderr.contains("global config") {
        errorf!(h, "a local error was labelled global: {:?}", merged.stderr);
    }
}

#[test]
fn TestRES_Merged_GlobalFileItselfMergedOnce() {
    let h = H::new();
    let global = format!("{}/sakusen/config.yml", h.home);
    res_write_global_yml(
        &h,
        &format!(
            "agents:\n  a: {{mode: headless, command: {:?}}}\nworkflows:\n  - name: g\n    agent: a\n    steps:\n      - name: s\n        prompt: x\n",
            h.stub_path
        ),
    );
    let stdout = res_validate_ok(&h, &[&global]);
    if !stdout.contains(&format!("{global} is valid")) {
        errorf!(h, "stdout = {stdout:?}");
    }
}

#[test]
fn TestRES_Warnings_NoListingOneWarning() {
    let h = H::new();
    h.write_file(".sakusen.yml", "max_workers: 2\n");
    h.write_file(".sakusen/workflows/a.yml", RES_STEP_BODY);
    h.write_file(".sakusen/workflows/b.yml", RES_STEP_BODY);
    let stdout = res_validate_ok(&h, &[]);
    let want = "warning: workflows: file(s) under .sakusen/workflows/ are hidden because there is no workflows listing in .sakusen.yml";
    if stdout.matches(want).count() != 1 {
        errorf!(h, "stdout = {stdout:?}, want exactly one {want:?}");
    }
}

#[test]
fn TestRES_Warnings_HiddenFileWithListing() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        &format!(
            "workflows:\n{}routines:\n  - name: r\n    workflow: bound\n    input: go\n",
            res_inline("listed")
        ),
    );
    h.write_file(".sakusen/workflows/stray.yml", RES_STEP_BODY);
    h.write_file(".sakusen/workflows/bound.yml", RES_STEP_BODY);
    let stdout = res_validate_ok(&h, &[]);
    if !stdout.contains("warning: workflow \"stray\" from ")
        || !stdout
            .contains("is hidden — add it to the .sakusen.yml workflows listing to make it active")
    {
        errorf!(h, "stdout = {stdout:?}");
    }
    if stdout.contains("workflow \"bound\"") {
        errorf!(h, "a routine-bound workflow warned: {stdout:?}");
    }
}

#[test]
fn TestRES_Warnings_SubMinuteCadence() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        &format!(
            "workflows:\n{}routines:\n  - name: fast\n    workflow: listed\n    input: go\n    cadence: \"@every 30s\"\n",
            res_inline("listed")
        ),
    );
    let stdout = res_validate_ok(&h, &[]);
    let want = "warning: routine \"fast\": sub-minute cadence \"@every 30s\" is observed at the scheduler's ~30s tick resolution, not to the second";
    if !stdout.contains(want) {
        errorf!(h, "stdout = {stdout:?}, want {want:?}");
    }
}

/// A project workflow fanning out by `nodes:` to `unit`, which it does not define.
const RES_FAN_PARENT: &str = "  - name: parent
    steps:
      - name: build
        fanout:
          workflow: unit
          nodes:
            - {name: a, input: \"do a\"}
";

#[test]
fn TestRES_FanoutChildren_GlobalOnlyChildPulledInHidden() {
    let h = H::new();
    res_write_global_yml(
        &h,
        "workflows:
  - name: unit
    steps:
      - name: unit-work
        prompt: \"global unit {{task.input}}\"
      - name: spread
        fanout: {from: unit-work, workflow: leaf}
  - name: leaf
    steps:
      - name: leaf-work
        prompt: x
  - name: unrelated
    steps:
      - name: s
        prompt: x
",
    );
    h.write_config(&format!("{}workflows:\n{RES_FAN_PARENT}", res_base(&h)));
    h.start_daemon();

    let wfs = res_project_list(&h);
    let names = res_names(&wfs);
    if names != ["parent", "unit", "leaf"] {
        errorf!(
            h,
            "names = {names:?}, want the listed parent, then its global child and that child's own child"
        );
    }
    if res_bool(&res_find(&h, &wfs, "parent"), "hidden") {
        errorf!(h, "the listed parent is hidden");
    }
    for child in ["unit", "leaf"] {
        if !res_bool(&res_find(&h, &wfs, child), "hidden") {
            errorf!(h, "pulled-in child {child} is not hidden");
        }
    }
}

#[test]
fn TestRES_FanoutChildren_GlobalChildRunsItsOwnDefinition() {
    let h = H::new();
    res_write_global_yml(
        &h,
        "workflows:\n  - name: unit\n    steps:\n      - name: unit-work\n        prompt: \"global unit {{task.input}}\"\n",
    );
    h.write_config(&format!("{}workflows:\n{RES_FAN_PARENT}", res_base(&h)));
    h.start_daemon();

    res_create(&h, &["--workflow", "parent", "go"]);
    res_wait_status(&h, 1, "completed");
    let child = h.task(2);
    if res_str(&child, "workflow") != "unit" {
        errorf!(h, "child task = {child}, want the unit workflow");
    }
    let got = h.captured_prompt(2, "unit-work");
    if !got.contains("global unit do a") {
        errorf!(h, "child prompt = {got:?}, want the global definition");
    }
}

#[test]
fn TestRES_FanoutChildren_ProjectDefinitionWins() {
    subtests(
        &[
            (
                "inline",
                "  - name: unit\n    steps:\n      - name: from-project\n        prompt: x\n",
                "",
            ),
            (
                "local-file",
                "",
                "steps:\n  - name: from-project\n    prompt: x\n",
            ),
        ],
        |(_, inline, file)| {
            let h = H::new();
            res_write_global_yml(
                &h,
                "workflows:\n  - name: unit\n    steps:\n      - name: from-global\n        prompt: x\n",
            );
            h.write_config(&format!(
                "{}workflows:\n{RES_FAN_PARENT}{inline}",
                res_base(&h)
            ));
            if !file.is_empty() {
                h.write_file(".sakusen/workflows/unit.yml", file);
            }
            h.start_daemon();

            let wfs = res_project_list(&h);
            let units = wfs
                .iter()
                .filter(|wf| wf["name"].as_str() == Some("unit"))
                .count();
            if units != 1 {
                errorf!(h, "unit listed {units} times in {:?}", res_names(&wfs));
            }
            let steps = res_step_names(&res_find(&h, &wfs, "unit"));
            if steps != ["from-project"] {
                errorf!(h, "unit steps = {steps:?}, want the project definition");
            }
        },
    );
}

#[test]
fn TestRES_FanoutChildren_MissingEverywhereFailsLoad() {
    let h = H::new();
    res_write_global_yml(&h, &format!("workflows:\n{}", res_inline("other")));
    h.write_file(".sakusen.yml", &format!("workflows:\n{RES_FAN_PARENT}"));
    res_load_fails(
        &h,
        "workflow \"parent\" step \"build\": fanout node \"a\" workflow \"unit\" is not defined",
    );
}

#[test]
fn TestRES_FanoutChildren_UnreferencedGlobalStaysOut() {
    let h = H::new();
    res_write_global_yml(
        &h,
        &format!(
            "workflows:\n{}{}",
            res_inline("unit"),
            res_inline("unrelated")
        ),
    );
    h.write_config(&format!("{}workflows:\n{RES_FAN_PARENT}", res_base(&h)));
    h.start_daemon();

    let names = res_names(&res_project_list(&h));
    if names.iter().any(|n| n == "unrelated") {
        errorf!(
            h,
            "names = {names:?}, want a global workflow no fan-out names kept out"
        );
    }
}

#[test]
fn TestRES_Warnings_FanoutChildIsNotHidden() {
    subtests(
        &[("merged", &[][..]), ("file-only", &["--file-only"][..])],
        |(_, mode)| {
            let h = H::new();
            h.write_file(
                ".sakusen.yml",
                &format!(
                    "workflows:
  - name: graph
    steps:
      - name: build
        fanout:
          workflow: node-unit
          nodes:
            - {{name: api, input: api}}
            - {{name: web, input: web, workflow: web-unit}}
  - name: graph2
    steps:
      - name: build
        fanout:
          workflow: shadowed
          nodes:
            - {{name: api, input: api, workflow: node-unit}}
"
                ),
            );
            for file in ["node-unit", "web-unit", "shadowed"] {
                h.write_file(&format!(".sakusen/workflows/{file}.yml"), RES_STEP_BODY);
            }
            let stdout = res_validate_ok(&h, mode);
            for child in ["node-unit", "web-unit"] {
                if stdout.contains(&format!("workflow \"{child}\" from ")) {
                    errorf!(
                        h,
                        "{mode:?}: fan-out child {child} warned hidden: {stdout:?}"
                    );
                }
            }
            if !stdout.contains("warning: workflow \"shadowed\" from ") {
                errorf!(
                    h,
                    "{mode:?}: a step-level workflow every node overrides must still warn: {stdout:?}"
                );
            }
        },
    );
}

const RES_GATED_GLOBAL: &str = "workflows:
  - name: gated
    steps:
      - name: review-dimensions
        parallel:
          branches:
            - name: correctness
              prompt: c
      - name: reviewing
        prompt: \"Reviewers said: {{steps.review-dimensions.context}}\"
      - name: wrap
        prompt: w
";

#[test]
fn TestRES_Warnings_OverlayDropsGlobalSteps() {
    subtests(
        &[("merged", &[][..]), ("file-only", &["--file-only"][..])],
        |(_, mode)| {
            let h = H::new();
            res_write_global_yml(&h, RES_GATED_GLOBAL);
            h.write_file(
                ".sakusen.yml",
                "workflows:\n  - name: gated\n    steps:\n      - reviewing\n",
            );
            let stdout = res_validate_ok(&h, mode);
            let want = "warning: workflow \"gated\": overlay drops global steps: review-dimensions, wrap (neither referenced nor redefined; list them as bare step refs to keep them, or ignore if the omission is intended)";
            if !stdout.contains(want) {
                errorf!(h, "{mode:?}: stdout = {stdout:?}, want {want:?}");
            }
            let want = "warning: workflow \"gated\": step \"reviewing\": prompt references {{steps.review-dimensions.context}}, which names no step or branch of workflow \"gated\" and resolves to an empty string";
            if !stdout.contains(want) {
                errorf!(h, "{mode:?}: stdout = {stdout:?}, want {want:?}");
            }
            if !stdout.contains(" is valid") {
                errorf!(h, "{mode:?}: warnings failed validation: {stdout:?}");
            }
        },
    );
}

#[test]
fn TestRES_Warnings_OverlayKeepingEveryStepIsQuiet() {
    let h = H::new();
    res_write_global_yml(&h, RES_GATED_GLOBAL);
    h.write_file(
        ".sakusen.yml",
        "workflows:
  - gated
  - name: other
    steps:
      - name: s
        prompt: \"{{steps.missing}}\"
",
    );
    h.write_file(
        ".sakusen/workflows/gated.yml",
        "steps:\n  - review-dimensions\n  - name: reviewing\n    prompt: mine\n  - wrap\n",
    );
    let stdout = res_validate_ok(&h, &[]);
    if stdout.contains("overlay drops global steps") {
        errorf!(h, "an overlay keeping every global step warned: {stdout:?}");
    }
    if !stdout.contains("workflow \"other\": step \"s\": prompt references {{steps.missing}}") {
        errorf!(h, "stdout = {stdout:?}, want the unknown ref in other");
    }
}

#[test]
fn TestRES_Warnings_UnknownStepRefs() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        "workflows:
  - name: w
    summarizer_prompt: \"{{steps.ghost-a}}\"
    steps:
      - name: first
        prompt: \"{{steps.first.context}} {{steps.p.context}} {{steps.b.context}} {{prompt.passage}} {{steps.ghost-b}} {{steps.ghost-b}}\"
        summarization_prompt: \"{{steps.ghost-c.context}}\"
      - name: p
        parallel:
          branches:
            - name: b
              prompt: \"{{steps.ghost-d}}\"
              summarization_prompt: \"{{steps.ghost-e}}\"
",
    );
    h.write_file(".sakusen/prompts/passage.md", "{{steps.ghost-f}}\n");
    let stdout = res_validate_ok(&h, &[]);
    let tail = "which names no step or branch of workflow \"w\" and resolves to an empty string";
    for (where_, placeholder) in [
        ("workflow \"w\": summarizer_prompt", "{{steps.ghost-a}}"),
        (
            "workflow \"w\": step \"first\": prompt",
            "{{steps.ghost-b}}",
        ),
        (
            "workflow \"w\": step \"first\": prompt",
            "{{steps.ghost-f}}",
        ),
        (
            "workflow \"w\": step \"first\": summarization_prompt",
            "{{steps.ghost-c.context}}",
        ),
        (
            "workflow \"w\": step \"p\": branch \"b\": prompt",
            "{{steps.ghost-d}}",
        ),
        (
            "workflow \"w\": step \"p\": branch \"b\": summarization_prompt",
            "{{steps.ghost-e}}",
        ),
    ] {
        let want = format!("warning: {where_} references {placeholder}, {tail}");
        if stdout.matches(&want).count() != 1 {
            errorf!(h, "stdout = {stdout:?}, want exactly one {want:?}");
        }
    }
    for known in ["steps.first.", "steps.p.", "steps.b."] {
        if stdout.contains(known) {
            errorf!(h, "a known step or branch warned ({known}): {stdout:?}");
        }
    }
}

#[test]
fn TestRES_Warnings_GlobalWorkflowsNotBlamed() {
    let h = H::new();
    res_write_global_yml(
        &h,
        "workflows:\n  - name: g\n    steps:\n      - name: s\n        prompt: \"{{steps.ghost}}\"\n",
    );
    h.write_file(".sakusen.yml", "workflows: [g]\n");
    let stdout = res_validate_ok(&h, &[]);
    if stdout.contains("{{steps.ghost}}") {
        errorf!(
            h,
            "a workflow adopted from the global tier warned in the project: {stdout:?}"
        );
    }
}

#[test]
fn TestRES_Includes_ProjectFileExtendsGlobal() {
    let h = H::new();
    h.write_config(&format!(
        "{}workflows:
  - name: w
    steps:
      - name: implementing
        prompt: \"[{{{{prompt.discipline}}}}]\"
",
        res_base(&h)
    ));
    h.write_file(
        &format!("{}/.sakusen/prompts/discipline.md", h.home),
        "GLOBAL RULES {{task.id}}\n",
    );
    h.write_file(
        ".sakusen/prompts/discipline.md",
        "{{prompt.global:discipline}}\nEXTRA {{task.id}}\n",
    );
    h.start_daemon();

    res_create(&h, &["--workflow", "w", "extend"]);
    res_wait_status(&h, 1, "completed");
    let got = h.captured_prompt(1, "implementing");
    if !got.contains("[GLOBAL RULES 1\nEXTRA 1]") {
        errorf!(
            h,
            "prompt = {got:?}, want the global passage inlined into the project file"
        );
    }
}

#[test]
fn TestRES_Includes_GlobalFormErrors() {
    subtests(
        &[
            (
                "in-step-prompt",
                "{{prompt.global:discipline}}",
                "",
                "GLOBAL\n",
                "{{prompt.global:discipline}} is only valid inside a project-tier prompt file (<project>/.sakusen/prompts/discipline.md)",
            ),
            (
                "other-name",
                "{{prompt.discipline}}",
                "{{prompt.global:other}}\n",
                "GLOBAL\n",
                "{{prompt.global:other}} in $PROJECT/.sakusen/prompts/discipline.md must name its own file ({{prompt.global:discipline}})",
            ),
            (
                "bad-name",
                "{{prompt.discipline}}",
                "{{prompt.global:bad name}}\n",
                "GLOBAL\n",
                "invalid prompt include name \"bad name\" in {{prompt.global:bad name}} in $PROJECT/.sakusen/prompts/discipline.md (letters, digits, dashes and underscores only)",
            ),
            (
                "missing-global",
                "{{prompt.discipline}}",
                "{{prompt.global:discipline}}\n",
                "",
                "prompt include {{prompt.global:discipline}} (in $PROJECT/.sakusen/prompts/discipline.md) not found (searched: $HOME/.sakusen/prompts/discipline.md)",
            ),
            (
                "global-includes-further",
                "{{prompt.discipline}}",
                "{{prompt.global:discipline}}\n",
                "{{prompt.other}}\n",
                "prompt include {{prompt.global:discipline}} (in $PROJECT/.sakusen/prompts/discipline.md): $HOME/.sakusen/prompts/discipline.md must not contain {{prompt.*}} placeholders (includes are one level deep)",
            ),
            (
                "in-global-file",
                "{{prompt.discipline}}",
                "",
                "{{prompt.global:discipline}}\n",
                "prompt include \"discipline\": {{prompt.global:...}} is only valid in project-tier prompt files, not in the global-tier $HOME/.sakusen/prompts/discipline.md",
            ),
            (
                "other-include-beside-global",
                "{{prompt.discipline}}",
                "{{prompt.global:discipline}} {{prompt.other}}\n",
                "GLOBAL\n",
                "prompt include \"discipline\": included files must not contain {{prompt.*}} placeholders (includes are one level deep)",
            ),
        ],
        |(_, prompt, project, global, want)| {
            let h = H::new();
            h.write_file(
                ".sakusen.yml",
                &format!("workflows:\n  - name: w\n    steps:\n      - name: s\n        prompt: {prompt:?}\n"),
            );
            if !project.is_empty() {
                h.write_file(".sakusen/prompts/discipline.md", project);
            }
            if !global.is_empty() {
                h.write_file(
                    &format!("{}/.sakusen/prompts/discipline.md", h.home),
                    global,
                );
            }
            h.write_file(".sakusen/prompts/other.md", "other\n");
            let want = want
                .replace("$PROJECT", &h.project_dir)
                .replace("$HOME", &h.home);
            res_load_fails(&h, &want);
        },
    );
}
