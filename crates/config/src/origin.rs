//! Where a resolved workflow and its steps are defined.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// A configuration tier that defines workflows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Global,
    Project,
}

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Tier::Global => "global",
            Tier::Project => "project",
        }
    }
}

/// The file that holds a definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub tier: Tier,
    pub file: PathBuf,
    /// Whether the definition is a `workflows:` entry in `.sakusen.yml` rather
    /// than a workflow file.
    pub inline: bool,
}

/// Where a top-level step comes from. Its branches and fanout nodes share it,
/// because a patch replaces those blocks whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepOrigin {
    /// Written at the site; a global site in a project workflow means the step
    /// is inherited.
    Defined(Site),
    /// Inserted by an overlay.
    Inserted(Site),
    /// Defined at `base` and patched by `overlay`; `appends` when the patch
    /// sets `prompt_append`.
    Patched { base: Site, overlay: Site, appends: bool },
}

impl StepOrigin {
    /// The file holding the step's own definition, under any patch.
    pub fn definition(&self) -> &Site {
        match self {
            StepOrigin::Defined(site) | StepOrigin::Inserted(site) => site,
            StepOrigin::Patched { base, .. } => base,
        }
    }
}

/// The origins of a workflow's parts.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Provenance {
    /// The workflow's own definition; `None` for the built-in and submitted ones.
    pub site: Option<Site>,
    /// The overlaid global workflow; set only for an overlay.
    pub base: Option<Site>,
    /// Top-level steps by name.
    pub steps: BTreeMap<String, StepOrigin>,
    /// The definition that sets `on_complete`; `None` leaves the config default.
    pub on_complete: Option<Site>,
    /// The definition that sets `summarizer_prompt`.
    pub summarizer_prompt: Option<Site>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, Workflow};
    use domain::instance::Env;
    use std::path::Path;

    struct Dirs {
        _tmp: tempfile::TempDir,
        home: PathBuf,
        project: PathBuf,
        env: Env,
    }

    /// A HOME and a project holding `files`, keyed `home/…` or `project/…`.
    fn dirs(files: &[(&str, &str)]) -> Dirs {
        let tmp = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = tmp.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let (home, project) = (tmp.path().join("home"), tmp.path().join("project"));
        let env = Env::from_vars(Some(home.clone().into_os_string()), None, tmp.path().to_path_buf());
        Dirs { _tmp: tmp, home, project, env }
    }

    impl Dirs {
        fn load(&self) -> Config {
            crate::load(&self.env, &self.project).unwrap()
        }

        fn global(&self, file: &str) -> Site {
            site(Tier::Global, &self.home, file)
        }

        fn project(&self, file: &str) -> Site {
            site(Tier::Project, &self.project, file)
        }
    }

    fn site(tier: Tier, root: &Path, file: &str) -> Site {
        Site { tier, file: root.join(file), inline: file == ".sakusen.yml" }
    }

    fn provenance(cfg: &Config, name: &str) -> Provenance {
        cfg.workflow(name).unwrap().provenance
    }

    fn steps(entries: &[(&str, StepOrigin)]) -> BTreeMap<String, StepOrigin> {
        entries.iter().map(|(n, o)| ((*n).to_owned(), o.clone())).collect()
    }

    const FLOW: &str = "on_complete: none\nsummarizer_prompt: sum\nsteps:\n  - {name: one, prompt: p1}\n  - {name: two, prompt: p2}\n  - {name: three, prompt: p3}\n";

    #[test]
    fn global_and_project_workflows() {
        let d = dirs(&[
            ("home/.sakusen.yml", "workflows:\n  - flow\n  - {name: ginline, steps: [{name: a, prompt: x}]}\n"),
            ("home/.sakusen/workflows/flow.yml", FLOW),
            ("project/.sakusen.yml", "workflows:\n  - flow\n  - ginline\n  - {name: pinline, steps: [{name: a, prompt: x}]}\n"),
            ("project/.sakusen/workflows/pfile.yml", "steps: [{name: a, prompt: x}]\n"),
        ]);
        let cfg = d.load();
        let at = d.global(".sakusen/workflows/flow.yml");
        let defined = StepOrigin::Defined(at.clone());
        assert_eq!(
            provenance(&cfg, "flow"),
            Provenance {
                site: Some(at.clone()),
                base: None,
                steps: steps(&[("one", defined.clone()), ("two", defined.clone()), ("three", defined)]),
                on_complete: Some(at.clone()),
                summarizer_prompt: Some(at),
            }
        );
        for (name, at) in [
            ("ginline", d.global(".sakusen.yml")),
            ("pinline", d.project(".sakusen.yml")),
            ("pfile", d.project(".sakusen/workflows/pfile.yml")),
        ] {
            let want = Provenance {
                site: Some(at.clone()),
                steps: steps(&[("a", StepOrigin::Defined(at))]),
                ..Provenance::default()
            };
            assert_eq!(provenance(&cfg, name), want, "{name}");
        }
    }

    #[test]
    fn overlay_steps_and_keys() {
        let overlay = "overlay:\n  patch:\n    two: {prompt_append: more}\n  insert:\n    - {after: two, step: {name: new, prompt: n}}\n";
        let d = dirs(&[
            ("home/.sakusen/workflows/flow.yml", FLOW),
            ("home/.sakusen/workflows/other.yml", FLOW),
            ("home/.sakusen/workflows/third.yml", FLOW),
            ("home/.sakusen.yml", "workflows: [flow, other, third]\n"),
            ("project/.sakusen.yml", "workflows:\n  - flow\n  - name: other\n    on_complete: merge\n    overlay: {remove: [one]}\n  - name: third\n    summarizer_prompt: own\n    overlay: {remove: [one]}\n"),
            ("project/.sakusen/workflows/flow.yml", overlay),
        ]);
        let cfg = d.load();
        let (base, own) = (d.global(".sakusen/workflows/flow.yml"), d.project(".sakusen/workflows/flow.yml"));
        assert_eq!(
            provenance(&cfg, "flow"),
            Provenance {
                site: Some(own.clone()),
                base: Some(base.clone()),
                steps: steps(&[
                    ("one", StepOrigin::Defined(base.clone())),
                    ("two", StepOrigin::Patched { base: base.clone(), overlay: own.clone(), appends: true }),
                    ("new", StepOrigin::Inserted(own)),
                    ("three", StepOrigin::Defined(base.clone())),
                ]),
                on_complete: Some(base.clone()),
                summarizer_prompt: Some(base),
            }
        );
        let other = provenance(&cfg, "other");
        assert_eq!(other.on_complete, Some(d.project(".sakusen.yml")));
        assert_eq!(other.summarizer_prompt, Some(d.global(".sakusen/workflows/other.yml")));
        assert_eq!(other.steps.keys().collect::<Vec<_>>(), ["three", "two"]);
        let third = provenance(&cfg, "third");
        assert_eq!(third.on_complete, Some(d.global(".sakusen/workflows/third.yml")));
        assert_eq!(third.summarizer_prompt, Some(d.project(".sakusen.yml")));
    }

    #[test]
    fn bare_step_references_keep_the_global_site() {
        let d = dirs(&[
            ("home/.sakusen/workflows/flow.yml", FLOW),
            ("home/.sakusen.yml", "workflows: [flow]\n"),
            ("project/.sakusen.yml", "workflows:\n  - name: flow\n    steps: [one, {name: mine, prompt: x}]\n"),
        ]);
        let got = provenance(&d.load(), "flow");
        let own = d.project(".sakusen.yml");
        assert_eq!(got.site, Some(own.clone()));
        assert_eq!(got.base, None);
        assert_eq!(got.on_complete, None);
        assert_eq!(
            got.steps,
            steps(&[
                ("one", StepOrigin::Defined(d.global(".sakusen/workflows/flow.yml"))),
                ("mine", StepOrigin::Defined(own)),
            ])
        );
    }

    #[test]
    fn adopted_fanout_children_and_tracks() {
        let d = dirs(&[
            ("home/.sakusen/workflows/child.yml", FLOW),
            ("home/.sakusen/tracks/gt/workflows/w.yml", FLOW),
            (
                "project/.sakusen.yml",
                "workflows:\n  - name: parent\n    steps:\n      - {name: f, fanout: {workflow: child, nodes: [{name: n, input: i}]}}\n",
            ),
            ("project/.sakusen/tracks/pt/workflows/w.yml", FLOW),
            ("home/.sakusen.yml", "git: {base_branch: main}\n"),
        ]);
        let cfg = d.load();
        for (name, at) in [
            ("child", d.global(".sakusen/workflows/child.yml")),
            ("gt:w", d.global(".sakusen/tracks/gt/workflows/w.yml")),
            ("pt:w", d.project(".sakusen/tracks/pt/workflows/w.yml")),
        ] {
            let got = provenance(&cfg, name);
            assert_eq!(got.site.as_ref(), Some(&at), "{name}");
            assert!(got.steps.len() == 3 && got.steps.values().all(|o| *o == StepOrigin::Defined(at.clone())), "{name}");
        }
    }

    #[test]
    fn stored_forms_leave_provenance_out() {
        let d = dirs(&[("project/.sakusen/workflows/flow.yml", FLOW), ("project/.sakusen.yml", "workflows: [flow]\n")]);
        let wf = d.load().workflow("flow").unwrap();
        let bare = Workflow { provenance: Provenance::default(), ..wf.clone() };
        assert_ne!(wf, bare);
        assert_eq!(wf.snapshot().unwrap(), bare.snapshot().unwrap());
        assert_eq!(Workflow::from_snapshot(&wf.snapshot().unwrap()).unwrap().provenance, Provenance::default());
        let submitted: Workflow = serde_json::from_str(r#"{"name":"flow"}"#).unwrap();
        assert_eq!(submitted.provenance, Provenance::default());
        // Overlays store these hashes as `based_on`, so they must never move.
        assert_eq!(crate::overlay::fingerprint(&wf.steps[0]), "1e15b729df90");
    }
}
