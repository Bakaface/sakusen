#![allow(non_snake_case)]
use conformance::prelude::*;

mod resolution_support;
use resolution_support::*;

#[test]
fn TestRES_Tiers_LaterTierWins() {
    let h = H::new();
    let agents = format!(
        "agents:
  a: {{mode: headless, command: \"{0}\"}}
  b: {{mode: headless, command: \"{0}\"}}
  c: {{mode: headless, command: \"{0}\"}}
",
        h.stub_path
    );
    h.write_global_config(&format!("default_agent: a\n{agents}"));
    h.write_config(&format!("git: {{base_branch: main}}\n{RES_SIMPLE}"));
    h.start_daemon();
    let m = h.mcp();

    let agent = || {
        res_first_step_agent(&res_find(
            &h,
            &res_workflows(&h, &m, &h.project_dir),
            "simple",
        ))
    };
    let got = agent();
    if got != "a" {
        errorf!(h, "with only the daemon file: agent = {got:?}, want a");
    }
    res_write_global_yml(&h, "default_agent: b\n");
    h.eventually(
        RES_CONFIG_WAIT,
        "global project-shaped file beats the daemon file",
        || agent() == "b",
    );
    h.write_config(&format!(
        "default_agent: c\ngit: {{base_branch: main}}\n{RES_SIMPLE}"
    ));
    h.eventually(
        RES_CONFIG_WAIT,
        "project file beats both global files",
        || agent() == "c",
    );
}

#[test]
fn TestRES_Tiers_BuiltinBranchTemplateAndOnComplete() {
    let h = H::new();
    h.write_config(&format!(
        "{}{RES_SIMPLE}",
        res_base(&h).replacen("on_complete: none\n", "", 1)
    ));
    h.hook("implementing", "echo built > built.txt");
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "My Task", "--slug", "my-task", "do it"]);
    res_wait_status(&h, 1, "completed");

    let branch = res_str(&h.task(1), "branch");
    if branch != "sakusen/1-my-task" {
        errorf!(
            h,
            "branch = {branch:?}, want the built-in template's sakusen/1-my-task"
        );
    }
    let got = h.must_git(&["show", &format!("{branch}:built.txt")]);
    if !got.contains("built") {
        errorf!(h, "default on_complete did not commit the work: {got:?}");
    }
    if h.git(&["show", "main:built.txt"]).code == 0 {
        errorf!(h, "default on_complete merged into main; want commit only");
    }
}

#[test]
fn TestRES_Tiers_MissingFilesAreSkipped() {
    let h = H::new();
    res_load_ok(&h);
    let out = h.sakusen(&["create", "x"]);
    if out.code == 0 || !out.stderr.contains("no .sakusen.yml found") {
        errorf!(
            h,
            "code={} stderr={:?}, want the missing project message rather than a load failure",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestRES_Tiers_MalformedGlobalFileFailsLoad() {
    subtests(
        &[
            ("daemon-file", "config.yaml"),
            ("project-shaped", "config.yml"),
        ],
        |(_, file)| {
            let h = H::new();
            h.write_file(&format!("{}/sakusen/{file}", h.home), "max_workers: [not\n");
            res_load_fails(&h, "");
        },
    );
}

#[test]
fn TestRES_Locations_DaemonFileFollowsXDG() {
    let h = H::new();
    h.write_file(
        &format!("{}/.config/sakusen/config.yaml", h.home),
        "max_workers: [not\n",
    );
    res_load_ok(&h);

    let out = h.sakusen_env([("XDG_CONFIG_HOME", "")], &["version"]);
    if out.code == 0 || !out.stderr.contains("failed to load config: ") {
        errorf!(
            h,
            "without XDG_CONFIG_HOME: code={} stderr={:?}, want ~/.config/sakusen/config.yaml to be read",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestRES_Locations_ProjectShapedFilePrecedence() {
    let h = H::new();
    h.write_file(&format!("{}/.sakusen.yml", h.home), "max_workers: [not\n");
    res_load_fails(&h, "");

    res_write_global_yml(&h, "max_workers: 2\n");
    res_load_ok(&h);
}

#[test]
fn TestRES_Locations_GlobalWorkflowDirBesideChosenFile() {
    let h = H::new();
    h.write_file(
        &format!("{}/.sakusen/workflows/Bad_Name.yml", h.home),
        "steps: []\n",
    );
    res_load_ok(&h);

    h.write_file(&format!("{}/.sakusen.yml", h.home), "max_workers: 2\n");
    res_load_fails(&h, "invalid filename \"Bad_Name.yml\"");
}

#[test]
fn TestRES_Locations_TrackAndPromptRootsIgnoreXDG() {
    let h = H::new();
    let xdg = format!("{}/xdg", h.root);
    let env = [("XDG_CONFIG_HOME", xdg.as_str())];
    h.write_file(
        &format!("{xdg}/.sakusen/tracks/Bad_Name/workflows/a.yml"),
        "steps: []\n",
    );
    let out = h.sakusen_env(env, &["version"]);
    if out.code != 0 {
        errorf!(
            h,
            "a tracks root under XDG_CONFIG_HOME was read: {:?}",
            out.stderr
        );
    }
    h.write_file(
        &format!("{}/.sakusen/tracks/Bad_Name/workflows/a.yml", h.home),
        "steps: []\n",
    );
    let out = h.sakusen_env(env, &["version"]);
    if out.code == 0
        || !out
            .stderr
            .contains("invalid track directory name \"Bad_Name\"")
    {
        errorf!(
            h,
            "code={} stderr={:?}, want ~/.sakusen/tracks read regardless of XDG_CONFIG_HOME",
            out.code,
            out.stderr
        );
    }

    let p = H::new();
    p.write_file(
        ".sakusen.yml",
        &format!(
            "{}workflows:
  - name: w
    steps:
      - name: s
        prompt: \"{{{{prompt.shared}}}}\"
",
            res_base(&p)
        ),
    );
    let pxdg = format!("{}/xdg", p.root);
    let penv = [("XDG_CONFIG_HOME", pxdg.as_str())];
    p.write_file(&format!("{pxdg}/.sakusen/prompts/shared.md"), "from xdg\n");
    let out = p.sakusen_env(penv, &["version"]);
    if out.code == 0 || !out.stderr.contains("{{prompt.shared}} not found") {
        errorf!(
            p,
            "code={} stderr={:?}, want a prompt under XDG_CONFIG_HOME to be ignored",
            out.code,
            out.stderr
        );
    }
    p.write_file(
        &format!("{}/.sakusen/prompts/shared.md", p.home),
        "from home\n",
    );
    let out = p.sakusen_env(penv, &["version"]);
    if out.code != 0 {
        errorf!(p, "~/.sakusen/prompts was not searched: {:?}", out.stderr);
    }
}

#[test]
fn TestRES_Scalars_EmptyStringInherits() {
    let h = H::new();
    res_write_global_yml(
        &h,
        &format!(
            "default_agent: glob\nagents:\n  glob: {{mode: headless, command: {:?}}}\n",
            h.stub_path
        ),
    );
    h.write_config(&format!(
        "default_agent: \"\"\ngit: {{base_branch: main}}\n{RES_SIMPLE}"
    ));
    h.start_daemon();

    let got = res_first_step_agent(&res_find(&h, &res_project_list(&h), "simple"));
    if got != "glob" {
        errorf!(h, "agent = {got:?}, want the inherited glob");
    }
}

#[test]
fn TestRES_Scalars_NonPositiveMaxWorkersInherits() {
    let h = H::new();
    h.write_global_config("max_workers: 1\n");
    h.write_config(&format!("max_workers: 0\n{}{RES_SIMPLE}", res_base(&h)));
    res_hold(&h, "implementing", "one");
    h.start_daemon();

    res_create(&h, &["first"]);
    res_create(&h, &["second"]);
    h.eventually(RES_HOLD_LIMIT, "one agent started", || {
        h.stub_calls("step").len() == 1
    });
    h.consistently(
        Duration::from_secs(1),
        "the inherited limit of one worker holds",
        || h.stub_calls("step").len() == 1,
    );
    res_release(&h, "one");
    res_wait_status(&h, 1, "completed");
    res_wait_status(&h, 2, "completed");
}

#[test]
fn TestRES_Scalars_ProjectMaxWorkersOverrides() {
    let h = H::new();
    h.write_global_config("max_workers: 1\n");
    h.write_config(&format!("max_workers: 2\n{}{RES_SIMPLE}", res_base(&h)));
    res_hold(&h, "implementing", "both");
    h.start_daemon();

    res_create(&h, &["first"]);
    res_create(&h, &["second"]);
    h.eventually(RES_HOLD_LIMIT, "both agents started at once", || {
        h.stub_calls("step").len() == 2
    });
    res_release(&h, "both");
    res_wait_status(&h, 1, "completed");
    res_wait_status(&h, 2, "completed");
}

#[test]
fn TestRES_Scalars_PollInterval() {
    subtests(
        &[
            (
                "project-invalid",
                "",
                "bogus",
                "invalid poll_interval \"bogus\": ",
            ),
            (
                "global-invalid",
                "config.yaml",
                "bogus",
                "invalid poll_interval \"bogus\": ",
            ),
            ("project-zero-ignored", "", "0s", ""),
            ("project-negative-ignored", "", "-5s", ""),
        ],
        |(_, file, value, want)| {
            let h = H::new();
            let body = format!("poll_interval: {value:?}\n");
            if file.is_empty() {
                h.write_file(".sakusen.yml", &body);
            } else {
                h.write_file(&format!("{}/sakusen/{file}", h.home), &body);
            }
            if want.is_empty() {
                res_load_ok(&h);
            } else {
                res_load_fails(&h, want);
            }
        },
    );
}

#[test]
fn TestRES_PerField_GitInheritsUnsetKeys() {
    let h = H::new();
    res_write_global_yml(&h, "git:\n  branch_template: \"glob/{{task_id}}\"\n");
    h.write_config(&format!("{}{RES_SIMPLE}", res_base(&h)));
    h.start_daemon();

    res_create(&h, &["branchy"]);
    res_wait_status(&h, 1, "completed");
    let got = res_str(&h.task(1), "branch");
    if got != "glob/1" {
        errorf!(
            h,
            "branch = {got:?}, want the template inherited from the global tier"
        );
    }
}

#[test]
fn TestRES_PerField_ExplicitZeroValuesAccepted() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        "tmux:
  hibernate_after: \"0\"
  max_live_sessions: 0
merge:
  clean_target_timeout: \"0\"
git:
  verify_timeout: \"0\"
  verify_parent_merges: false
",
    );
    res_load_ok(&h);
    res_validate_ok(&h, &[]);
}

#[test]
fn TestRES_PerField_VerifyCommandInheritedPerKey() {
    let h = H::new();
    let marker = format!("{}/verified", h.root);
    res_write_global_yml(&h, &format!("git:\n  verify_command: \"touch {marker}\"\n"));
    h.write_config(&simple_workflow_yaml(&h).replacen(
        "  base_branch: main\n",
        "  base_branch: main\n  verify_timeout: 5m\n",
        1,
    ));
    h.hook("implementing", "echo v > v.txt");
    h.start_daemon();

    res_create(&h, &["verify me"]);
    res_wait_status(&h, 1, "completed");
    h.assert_merged(1);
    if !res_exists(&marker) {
        errorf!(
            h,
            "verify_command from the global tier did not run under a project that set only verify_timeout"
        );
    }
}

#[test]
fn TestRES_PerField_InvalidValuesFailLoad() {
    subtests(
        &[
            (
                "hibernate",
                "tmux:\n  hibernate_after: nope\n",
                "invalid tmux.hibernate_after \"nope\": ",
            ),
            (
                "sessions",
                "tmux:\n  max_live_sessions: -1\n",
                "invalid tmux.max_live_sessions -1: must not be negative",
            ),
            (
                "clean-target",
                "merge:\n  clean_target_timeout: nope\n",
                "invalid merge.clean_target_timeout \"nope\": ",
            ),
            (
                "ignore-paths",
                "merge:\n  ignore_paths: [\"a\", \"\"]\n",
                "invalid merge.ignore_paths[1]: pattern must not be empty",
            ),
            (
                "verify-timeout",
                "git:\n  verify_timeout: nope\n",
                "invalid git.verify_timeout \"nope\": ",
            ),
            (
                "commit-timeout",
                "git:\n  commit_message_timeout: nope\n",
                "invalid git.commit_message_timeout \"nope\": ",
            ),
            (
                "commit-timeout-zero",
                "git:\n  commit_message_timeout: 0s\n",
                "invalid git.commit_message_timeout \"0s\": must be positive",
            ),
        ],
        |(_, body, want)| {
            let h = H::new();
            h.write_file(".sakusen.yml", body);
            res_load_fails(&h, want);
        },
    );
}

#[test]
fn TestRES_PerField_AnimationOptionBoolean() {
    let h = H::new();
    h.write_file(".sakusen.yml", "options:\n  animation: false\n");
    res_validate_ok(&h, &["--file-only"]);

    // The object form of older releases is a type error.
    h.write_file(
        ".sakusen.yml",
        "options:\n  animation:\n    enabled: false\n",
    );
    res_validate_fails(&h, "parse yaml: ", &["--file-only"]);
}

#[test]
fn TestRES_PerField_ActivityOptionBoolean() {
    let h = H::new();
    h.write_file(".sakusen.yml", "options:\n  activity: false\n");
    res_validate_ok(&h, &["--file-only"]);

    h.write_file(".sakusen.yml", "options:\n  activity: maybe\n");
    res_validate_fails(&h, "parse yaml: ", &["--file-only"]);
}

#[test]
fn TestRES_Replaced_NotificationsBlockResetsOmittedKeys() {
    let h = H::new();
    res_write_global_yml(&h, "notifications:\n  enabled: true\n  on_complete: true\n");
    h.write_config(&format!(
        "{}notifications:\n  enabled: true\n{RES_SIMPLE}",
        res_base(&h)
    ));
    h.start_daemon();

    res_create(&h, &["quiet"]);
    res_wait_status(&h, 1, "completed");
    h.consistently(
        Duration::from_secs(1),
        "on_complete stays reset by the project block",
        || h.notifications().is_empty(),
    );
}

#[test]
fn TestRES_Replaced_NotificationsInheritedWhenBlockAbsent() {
    let h = H::new();
    res_write_global_yml(&h, "notifications:\n  enabled: true\n  on_complete: true\n");
    h.write_config(&format!("{}{RES_SIMPLE}", res_base(&h)));
    h.start_daemon();

    res_create(&h, &["noisy"]);
    res_wait_status(&h, 1, "completed");
    h.eventually(RES_CONFIG_WAIT, "the inherited block notifies", || {
        !h.notifications().is_empty()
    });
}

#[test]
fn TestRES_Replaced_MergeConflictsBlock() {
    let h = H::new();
    res_write_global_yml(&h, "merge_conflicts:\n  prompt: \"{{prompt.absent}}\"\n");
    h.write_file(".sakusen.yml", "max_workers: 2\n");
    res_load_fails(&h, "{{prompt.absent}} not found");

    h.write_file(
        ".sakusen.yml",
        "merge_conflicts:\n  prompt: \"resolve it\"\n",
    );
    res_load_ok(&h);
}

#[test]
fn TestRES_Replaced_SyncPaths() {
    let h = H::new();
    res_write_global_yml(&h, "worktree-sync-paths:\n  copy: [from-global.txt]\n");
    h.write_config(&format!(
        "{}worktree-sync-paths:\n  copy: [from-project.txt]\n{RES_SIMPLE}",
        res_base(&h)
    ));
    h.write_file("from-global.txt", "g\n");
    h.write_file("from-project.txt", "p\n");
    let listing = format!("{}/listing", h.root);
    h.hook("implementing", &format!("ls -a > {listing:?}"));
    h.start_daemon();

    res_create(&h, &["sync"]);
    res_wait_status(&h, 1, "completed");
    let got = res_read_file(&h, &listing);
    if !got.contains("from-project.txt") || got.contains("from-global.txt") {
        errorf!(
            h,
            "worktree listing = {got:?}, want only the project's sync path"
        );
    }
}

#[test]
fn TestRES_Replaced_SetupCommands() {
    let h = H::new();
    let global = format!("{}/global-ran", h.root);
    let project = format!("{}/project-ran", h.root);
    res_write_global_yml(
        &h,
        &format!("worktree-setup-commands:\n  - \"touch {global}\"\n"),
    );
    h.write_config(&format!(
        "{}worktree-setup-commands:\n  - \"touch {project}\"\n{RES_SIMPLE}",
        res_base(&h)
    ));
    h.start_daemon();

    res_create(&h, &["setup"]);
    res_wait_status(&h, 1, "completed");
    if !res_exists(&project) || res_exists(&global) {
        errorf!(
            h,
            "project ran={} global ran={}, want only the project's list",
            res_exists(&project),
            res_exists(&global)
        );
    }
}

#[test]
fn TestRES_Replaced_VerificationBlockRejected() {
    let h = H::new();
    h.write_file(".sakusen.yml", "verification:\n  max_retries: 1\n");
    res_validate_fails(&h, "parse yaml: ", &["--file-only"]);
}

#[test]
fn TestRES_Agents_RecordReplacedWhole() {
    let h = H::new();
    res_write_global_yml(
        &h,
        &format!(
            "agents:
  stub:
    mode: headless
    command: \"{}\"
    env: {{CONF_FROM_GLOBAL: \"1\", CONF_SHARED: global}}
",
            h.stub_path
        ),
    );
    h.write_config(&format!(
        "default_agent: stub
agents:
  stub:
    mode: headless
    command: \"{}\"
    env: {{CONF_SHARED: project}}
poll_interval: 100ms
git: {{base_branch: main}}
on_complete: none
{RES_SIMPLE}",
        h.stub_path
    ));
    h.start_daemon();

    res_create(&h, &["env"]);
    res_wait_status(&h, 1, "completed");
    let calls = h.stub_calls("step");
    if calls.len() != 1 {
        fatalf!(h, "stub step calls = {}, want 1", calls.len());
    }
    let shared = calls[0].env.get("CONF_SHARED").map(String::as_str);
    if shared != Some("project") {
        errorf!(h, "CONF_SHARED = {shared:?}, want project");
    }
    if let Some(v) = calls[0].env.get("CONF_FROM_GLOBAL") {
        errorf!(
            h,
            "CONF_FROM_GLOBAL = {v:?} leaked from the replaced global record"
        );
    }
}

#[test]
fn TestRES_Agents_MapMergesPerSlugAcrossTiers() {
    let h = H::new();
    res_write_global_yml(
        &h,
        &format!(
            "agents:\n  from-global: {{mode: headless, command: {:?}}}\n",
            h.stub_path
        ),
    );
    h.write_config(&format!(
        "default_agent: local
agents:
  local: {{mode: headless, command: {:?}}}
git: {{base_branch: main}}
workflows:
  - name: w
    agent: from-global
    steps:
      - name: uses-global
        prompt: \"x\"
      - name: uses-local
        agent: local
        prompt: \"y\"
",
        h.stub_path
    ));
    h.start_daemon();

    let wf = res_find(&h, &res_project_list(&h), "w");
    let first = &wf["steps"][0]["agent"];
    if first.as_str() != Some("from-global") {
        errorf!(h, "uses-global agent = {first}");
    }
    let second = &wf["steps"][1]["agent"];
    if second.as_str() != Some("local") {
        errorf!(h, "uses-local agent = {second}");
    }
}

#[test]
fn TestRES_Agents_AliasRepointedByLocalTier() {
    let h = H::new();
    let agents = format!(
        "agents:
  one: {{mode: headless, command: {0:?}, env: {{CONF_AGENT: one}}}}
  two: {{mode: headless, command: {0:?}, env: {{CONF_AGENT: two}}}}
",
        h.stub_path
    );
    res_write_global_yml(&h, &format!("{agents}agent_aliases:\n  fast: one\n"));
    h.write_config(&format!(
        "default_agent: fast\nagent_aliases:\n  fast: two\npoll_interval: 100ms\non_complete: none\ngit: {{base_branch: main}}\n{RES_SIMPLE}"
    ));
    h.start_daemon();

    res_create(&h, &["alias"]);
    res_wait_status(&h, 1, "completed");
    let calls = h.stub_calls("step");
    if calls.len() != 1 || calls[0].env.get("CONF_AGENT").map(String::as_str) != Some("two") {
        errorf!(h, "calls = {calls:?}, want one call using agent two");
    }
}

#[test]
fn TestRES_Routines_ProjectFileReplacesGlobal() {
    let h = H::new();
    res_write_global_yml(
        &h,
        &format!(
            "{}{RES_SIMPLE}routines:\n  - name: glob-routine\n    workflow: simple\n    input: go\n",
            res_base(&h)
        ),
    );
    h.write_config(&format!("{}{RES_SIMPLE}", res_base(&h)));
    h.start_daemon();

    let out = h.must_sakusen(&["routines", "list"]);
    if out.contains("glob-routine") {
        errorf!(h, "project inherited the global routine: {out:?}");
    }
}

#[test]
fn TestRES_Routines_GlobalKeptWithoutProjectFile() {
    let h = H::new();
    res_write_global_yml(
        &h,
        &format!(
            "{}{RES_SIMPLE}routines:\n  - name: glob-routine\n    workflow: simple\n    input: go\n",
            res_base(&h)
        ),
    );
    h.start_daemon();

    let (text, is_err) = h
        .mcp()
        .must_call("list_routines", json!({"project_path": h.project_dir}));
    if is_err || !text.contains("glob-routine") {
        errorf!(
            h,
            "isErr={is_err} text={text:?}, want the global routine with no project file on top"
        );
    }
}

#[test]
fn TestRES_Root_NearestMarkerBelowToplevel() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.write_file("sub/.sakusen.yml", &simple_workflow_yaml(&h));
    h.write_file("sub/deep/keep.txt", "x\n");
    h.must_git(&["add", "sub"]);
    h.must_git(&["commit", "-m", "sub project"]);
    h.start_daemon();

    let out = h.sakusen_in(
        format!("{}/sub/deep", h.project_dir),
        &["create", "--title", "t", "--no-worktree", "from sub"],
    );
    if out.code != 0 {
        fatalf!(h, "create: {}", out.stderr);
    }
    let got = res_str(&h.task(1), "project_path");
    let want = format!("{}/sub", h.project_dir);
    if got != want {
        errorf!(
            h,
            "project_path = {got:?}, want the nearest marker directory"
        );
    }
}

#[test]
fn TestRES_Root_NoMarkerUsesToplevelWithoutProjectConfig() {
    let h = H::new();
    h.write_file("sub/keep.txt", "x\n");
    h.start_daemon();

    let m = h.mcp();
    let got = res_call(&h, &m, "list_workflows", json!({}));
    if got["project_path"].as_str() != Some(h.project_dir.as_str()) {
        errorf!(
            h,
            "project_path = {}, want the git toplevel {}",
            got["project_path"],
            h.project_dir
        );
    }
    let names = res_names(
        got["workflows"]
            .as_array()
            .map_or(&[], |wfs| wfs.as_slice()),
    );
    if names != ["default"] {
        errorf!(
            h,
            "workflows = {names:?}, want only the built-in default with no project config"
        );
    }
}

#[test]
fn TestRES_Root_SearchStopsAtToplevel() {
    let h = H::new();
    let outer = format!("{}/outer", h.root);
    h.write_file(
        &format!("{outer}/.sakusen.yml"),
        &format!("{}name: [broken\n", res_base(&h)),
    );
    let inner = format!("{outer}/inner");
    h.write_file(&format!("{inner}/keep.txt"), "x\n");
    h.must_git_in(&inner, &["init", "-b", "main"]);

    let out = h.sakusen_in(&inner, &["version"]);
    if out.code != 0 {
        errorf!(
            h,
            "a marker above the git toplevel was read: {:?}",
            out.stderr
        );
    }
}

#[test]
fn TestRES_Root_OutsideRepositoryChecksStartDirOnly() {
    let h = H::new();
    let outside = format!("{}/plain", h.root);
    h.write_file(&format!("{outside}/.sakusen.yml"), "max_workers: [not\n");
    h.write_file(&format!("{outside}/below/keep.txt"), "x\n");

    let out = h.sakusen_in(&outside, &["version"]);
    if out.code == 0 || !out.stderr.contains("failed to load config: ") {
        errorf!(
            h,
            "code={} stderr={:?}, want the start directory's marker to be read",
            out.code,
            out.stderr
        );
    }
    let out = h.sakusen_in(format!("{outside}/below"), &["version"]);
    if out.code != 0 {
        errorf!(
            h,
            "climbed out of a non-repository directory: {:?}",
            out.stderr
        );
    }
}

#[test]
fn TestRES_Root_HomeDotfileIsNotAProjectMarker() {
    let h = H::new();
    h.write_file(&format!("{}/.sakusen.yml", h.home), "max_workers: 2\n");
    let below = format!("{}/below", h.home);
    h.write_file(&format!("{below}/keep.txt"), "x\n");

    let out = h.sakusen_in(&below, &["create", "x"]);
    if out.code == 0 || !out.stderr.contains("no .sakusen.yml found") {
        errorf!(
            h,
            "code={} stderr={:?}, want ~/.sakusen.yml not to count as a project",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestRES_Root_SymlinkedStartDirResolves() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let link = format!("{}/link", h.root);
    if let Err(e) = std::os::unix::fs::symlink(&h.project_dir, &link) {
        fatalf!(h, "symlink: {e}");
    }
    h.start_daemon();

    let out = h.sakusen_in(
        &link,
        &["create", "--title", "t", "--no-worktree", "through link"],
    );
    if out.code != 0 {
        fatalf!(h, "create: {}", out.stderr);
    }
    let got = res_str(&h.task(1), "project_path");
    if got != h.project_dir {
        errorf!(
            h,
            "project_path = {got:?}, want the resolved {}",
            h.project_dir
        );
    }
}

#[test]
fn TestRES_Root_ExplicitMCPPathHasNoUpwardSearch() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let sub = format!("{}/sub", h.project_dir);
    h.write_file(&format!("{sub}/keep.txt"), "x\n");
    let link = format!("{}/link", h.root);
    if let Err(e) = std::os::unix::fs::symlink(&sub, &link) {
        fatalf!(h, "symlink: {e}");
    }
    h.start_daemon();

    let m = h.mcp();
    let got = res_call(&h, &m, "list_workflows", json!({"project_path": link}));
    if got["project_path"].as_str() != Some(sub.as_str()) {
        errorf!(
            h,
            "project_path = {}, want the symlink-resolved {sub} with no upward search",
            got["project_path"]
        );
    }
}

#[test]
fn TestRES_Requirement_NoProjectFileMessage() {
    let h = H::new();
    let commands: [&[&str]; 5] = [
        &["create", "x"],
        &["agents"],
        &["list"],
        &["routines", "list"],
        &["tracks", "list"],
    ];
    for args in commands {
        let out = h.sakusen(args);
        if out.code == 0
            || !out
                .stderr
                .contains("no .sakusen.yml found — run 'sakusen init' first")
        {
            errorf!(h, "{args:?}: code={} stderr={:?}", out.code, out.stderr);
        }
    }
}

#[test]
fn TestRES_Requirement_ExemptCommandsRun() {
    let h = H::new();
    let commands: [&[&str]; 24] = [
        &["version"],
        &["help"],
        &["completion"],
        &["daemon", "status"],
        &["projects", "list"],
        &["depends-on", "list", "1"],
        &["stop", "1"],
        &["start", "1"],
        &["tasks"],
        &["edit", "1", "--title", "t"],
        &["delete", "1"],
        &["retry", "1"],
        &["retry-merge", "1"],
        &["revert", "1"],
        &["continue", "1"],
        &["logs", "1"],
        &["cleanup", "1"],
        &["attach", "1"],
        &["detach", "1"],
        &["attach-branch", "1"],
        &["step-output", "1"],
        &["publish-items", "--file", "absent.json"],
        &["wait", "1"],
        &["wait-for-tasks", "1", "2"],
    ];
    for args in commands {
        let out = h.sakusen(args);
        if out.stderr.contains("no .sakusen.yml found") {
            errorf!(h, "{args:?} demanded a project: {:?}", out.stderr);
        }
    }
}

#[test]
fn TestRES_Requirement_LoadFailureFailsEveryCommandExceptValidate() {
    let h = H::new();
    h.write_file(".sakusen.yml", "poll_interval: bogus\n");
    let commands: [&[&str]; 3] = [&["version"], &["tasks"], &["daemon", "status"]];
    for args in commands {
        let out = h.sakusen(args);
        if out.code == 0 || !out.stderr.contains("failed to load config: ") {
            errorf!(h, "{args:?}: code={} stderr={:?}", out.code, out.stderr);
        }
    }
    let out = h.sakusen(&["validate"]);
    if out.stderr.contains("failed to load config: ") {
        errorf!(
            h,
            "validate used the generic load failure: {:?}",
            out.stderr
        );
    }
}

#[test]
fn TestRES_Requirement_ToplevelWithoutMarkerReadsNoProjectFile() {
    let h = H::new();
    h.write_file("sub/keep.txt", "x\n");
    let out = h.sakusen_in(format!("{}/sub", h.project_dir), &["create", "x"]);
    if out.code == 0 || !out.stderr.contains("no .sakusen.yml found") {
        errorf!(h, "code={} stderr={:?}", out.code, out.stderr);
    }
}

#[test]
fn TestRES_Requirement_ProjectNameDefaultsToDirectoryName() {
    let h = H::new();
    h.write_config(&format!("{}{RES_SIMPLE}", res_base(&h)));
    h.start_daemon();
    let m = h.mcp();
    let got = res_call(
        &h,
        &m,
        "list_workflows",
        json!({"project_path": h.project_dir}),
    );
    if got["project_name"].as_str() != Some("project") {
        errorf!(
            h,
            "project_name = {}, want the directory's base name",
            got["project_name"]
        );
    }
}

#[test]
fn TestRES_Requirement_DaemonLoadsRegisteredProjectByDirectory() {
    let h = H::new();
    let sub = format!("{}/sub", h.project_dir);
    h.write_config(&simple_workflow_yaml(&h));
    h.write_file(&format!("{sub}/keep.txt"), "x\n");
    h.start_daemon();

    // The parent's .sakusen.yml must not apply to a project registered at sub.
    let m = h.mcp();
    let names = res_names(&res_workflows(&h, &m, &sub));
    if names != ["default"] {
        errorf!(
            h,
            "workflows = {names:?}, want no project tier for a directory without its own file"
        );
    }
}

#[test]
fn TestRES_Requirement_BackfillContextRemoved() {
    let h = H::new();
    let out = h.sakusen(&["backfill-context"]);
    if out.code == 0 || !out.stderr.contains("unknown command") {
        errorf!(
            h,
            "code={} stderr={:?}, want backfill-context to be an unknown command",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestRES_Freshness_ProjectFileEdit() {
    let h = H::new();
    h.write_config(&format!("{}{RES_SIMPLE}", res_base(&h)));
    h.start_daemon();
    let m = h.mcp();
    let names = res_names(&res_workflows(&h, &m, &h.project_dir));
    if names != ["simple"] {
        fatalf!(h, "names = {names:?}");
    }

    h.write_config(&format!(
        "{}{}",
        res_base(&h),
        RES_SIMPLE.replacen("simple", "edited", 1)
    ));
    h.eventually(
        RES_CONFIG_WAIT,
        "the edited list reaches the daemon without a restart",
        || res_names(&res_workflows(&h, &m, &h.project_dir)) == ["edited"],
    );
}

#[test]
fn TestRES_Freshness_WorkflowDirectoryAndGlobalFiles() {
    let h = H::new();
    h.write_config(&res_base(&h));
    h.start_daemon();
    let m = h.mcp();

    let listed = |name: &str| {
        res_names(&res_workflows(&h, &m, &h.project_dir))
            .iter()
            .any(|n| n == name)
    };
    let body = "steps:\n  - name: s\n    prompt: x\n";

    h.write_file(".sakusen/workflows/from-dir.yml", body);
    h.eventually(RES_CONFIG_WAIT, "a project workflow file appears", || {
        listed("from-dir")
    });

    h.write_file(".sakusen/tracks/tr/workflows/run.yml", body);
    h.eventually(RES_CONFIG_WAIT, "a project track workflow appears", || {
        listed("tr:run")
    });

    h.write_file(
        &format!("{}/.sakusen/tracks/hometrack/workflows/run.yml", h.home),
        body,
    );
    h.eventually(RES_CONFIG_WAIT, "a global track workflow appears", || {
        listed("hometrack:run")
    });
}

#[test]
fn TestRES_Freshness_GlobalWorkflowDirAndFile() {
    let h = H::new();
    res_write_global_yml(&h, &res_base(&h));
    h.start_daemon();
    let m = h.mcp();

    let listed = |name: &str| {
        res_names(&res_workflows(&h, &m, &h.project_dir))
            .iter()
            .any(|n| n == name)
    };
    h.write_file(
        &format!("{}/sakusen/.sakusen/workflows/g-file.yml", h.home),
        "steps:\n  - name: s\n    prompt: x\n",
    );
    h.eventually(RES_CONFIG_WAIT, "a global workflow file appears", || {
        listed("g-file")
    });

    res_write_global_yml(
        &h,
        &format!(
            "{}workflows:\n  - name: g-inline\n    steps:\n      - name: s\n        prompt: x\n",
            res_base(&h)
        ),
    );
    h.eventually(RES_CONFIG_WAIT, "a global config edit appears", || {
        listed("g-inline")
    });
}

#[test]
fn TestRES_Freshness_MaxWorkersNotReloadedPerProject() {
    let h = H::new();
    h.write_config(&format!("max_workers: 1\n{}{RES_SIMPLE}", res_base(&h)));
    res_hold(&h, "implementing", "hold");
    h.start_daemon();

    h.write_config(&format!("max_workers: 2\n{}{RES_SIMPLE}", res_base(&h)));
    res_create(&h, &["first"]);
    res_create(&h, &["second"]);
    h.eventually(RES_HOLD_LIMIT, "one agent started", || {
        h.stub_calls("step").len() == 1
    });
    h.consistently(
        Duration::from_secs(1),
        "the worker limit stays at its start-time value",
        || h.stub_calls("step").len() == 1,
    );
    res_release(&h, "hold");
    res_wait_status(&h, 1, "completed");
    res_wait_status(&h, 2, "completed");
}

#[test]
fn TestRES_Freshness_WorkflowFileEditSkipsExistingTask() {
    let h = H::new();
    h.write_config(&res_parked_config(&h, "  - two\n"));
    h.write_file(
        ".sakusen/workflows/two.yml",
        "steps:\n  - name: work\n    prompt: original work\n",
    );
    res_park_task(&h);

    h.write_file(
        ".sakusen/workflows/two.yml",
        "steps:\n  - name: work\n    prompt: edited work\n",
    );
    res_start_parked(&h);
    let got = h.captured_prompt(1, "work");
    if !got.contains("original work") {
        errorf!(
            h,
            "prompt = {got:?}, want the definition from task creation"
        );
    }
}

#[test]
fn TestRES_Binding_EmptyNameStaysEmpty() {
    let h = H::new();
    h.write_config(&format!("{}{RES_SIMPLE}", res_base(&h)));
    h.start_daemon();
    res_create(&h, &["implicit"]);
    res_wait_status(&h, 1, "completed");
    let got = res_str(&h.task(1), "workflow");
    if !got.is_empty() {
        errorf!(h, "workflow = {got:?}, want empty for the project default");
    }
    res_create(&h, &["--workflow", "simple", "explicit"]);
    res_wait_status(&h, 2, "completed");
    let got = res_str(&h.task(2), "workflow");
    if got != "simple" {
        errorf!(h, "workflow = {got:?}, want simple");
    }
}

#[test]
fn TestRES_Binding_ConfigEditDoesNotReachExistingTask() {
    let h = H::new();
    h.write_config(&res_parked_config(&h, &res_workflow_two("original work")));
    res_park_task(&h);

    h.write_config(&res_parked_config(&h, &res_workflow_two("edited work")));
    res_start_parked(&h);
    let got = h.captured_prompt(1, "work");
    if !got.contains("original work") {
        errorf!(
            h,
            "prompt = {got:?}, want the definition stored at creation"
        );
    }
}

#[test]
fn TestRES_Binding_RemovedWorkflowStillRunsExistingTask() {
    let h = H::new();
    h.write_config(&res_parked_config(&h, &res_workflow_two("work")));
    res_park_task(&h);

    h.write_config(&res_parked_config(&h, &res_inline("other")));
    h.must_sakusen(&["start", "1"]);
    h.eventually(RES_HOLD_LIMIT, "the task reaches a terminal status", || {
        let status = res_str(&h.task(1), "status");
        status == "completed" || status == "failed"
    });
    let status = res_str(&h.task(1), "status");
    if status != "completed" {
        errorf!(
            h,
            "status = {status:?}, want the task to finish on its stored definition"
        );
    }
}

#[test]
fn TestRES_LoadFailure_ListRequestsReportAndFixRecovers() {
    let h = H::new();
    h.write_config(&format!("{}{RES_SIMPLE}", res_base(&h)));
    h.start_daemon();
    let m = h.mcp();
    res_workflows(&h, &m, &h.project_dir);

    h.write_file(".sakusen.yml", "poll_interval: bogus\n");
    h.eventually(
        RES_CONFIG_WAIT,
        "list_routines reports the broken config",
        || {
            let (text, is_err) =
                m.must_call("list_routines", json!({"project_path": h.project_dir}));
            is_err
                && text.contains("failed to load project config: ")
                && text.contains("invalid poll_interval \"bogus\"")
        },
    );

    h.write_file(".sakusen.yml", &format!("{}{RES_SIMPLE}", res_base(&h)));
    h.eventually(RES_CONFIG_WAIT, "fixing the file recovers", || {
        let (_, is_err) = m.must_call("list_routines", json!({"project_path": h.project_dir}));
        !is_err
    });
}
