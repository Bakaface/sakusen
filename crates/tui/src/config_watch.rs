//! The project's configuration, loaded again when a file it read changes.
//! Blocking I/O, on the render loop's thread.

use crate::app::{App, Screen};
use config::prompts::Passage;
use config::{Config, Mode, Snapshot};
use domain::instance::Env;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A configuration and the passages its prompts include, by include name.
pub(crate) struct Loaded {
    pub(crate) config: Config,
    pub(crate) passages: BTreeMap<String, Passage>,
}

pub(crate) struct ConfigWatch {
    env: Env,
    root: PathBuf,
    /// The last load; `None` before the first one and after a failed one.
    snapshot: Option<Snapshot>,
}

impl ConfigWatch {
    pub(crate) fn new(env: Env, root: PathBuf) -> ConfigWatch {
        ConfigWatch { env, root, snapshot: None }
    }

    pub(crate) fn env(&self) -> &Env {
        &self.env
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// `None` while the last load still matches the files; otherwise a new
    /// load. A failed load is tried again on every call.
    pub(crate) fn poll(&mut self) -> Option<Result<Loaded, String>> {
        if self.snapshot.as_ref().is_some_and(|s| s.is_fresh(&self.env)) {
            return None;
        }
        self.snapshot = None;
        Some(self.load())
    }

    /// Gives `app` a changed configuration while its workflow screen shows.
    pub(crate) fn follow(&mut self, app: &mut App) {
        if matches!(app.screen, Screen::Workflow) {
            self.refresh(app);
        }
    }

    /// Opens the workflow picker over the configuration as it is on disk.
    pub(crate) fn open_picker(&mut self, app: &mut App) {
        self.refresh(app);
        app.open_workflow_picker();
    }

    /// Gives `app` the configuration at once when it changed.
    pub(crate) fn refresh(&mut self, app: &mut App) {
        if let Some(result) = self.poll() {
            app.config_loaded(result);
        }
    }

    fn load(&mut self) -> Result<Loaded, String> {
        let snapshot = config::load_tracked(&self.env, &self.root, Mode::Load).map_err(|e| e.to_string())?;
        let config = Config::clone(snapshot.config());
        let passages = config::prompts::passages(&config)?;
        self.snapshot = Some(snapshot);
        Ok(Loaded { config, passages })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn loaded(watch: &mut ConfigWatch) -> Loaded {
        watch.poll().expect("a changed input loads again").unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn edits_load_again_and_errors_recover() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, project) = (tmp.path().join("home"), tmp.path().join("project"));
        let flow = project.join(".sakusen/workflows/flow.yml");
        let passage = home.join(".sakusen/prompts/p.md");
        write(&project.join(".sakusen.yml"), "workflows: [flow]\n");
        write(&flow, "steps: [{name: a, prompt: 'x {{prompt.p}}'}]\n");
        write(&passage, "one\n");
        let env = Env::from_vars(Some(home.clone().into_os_string()), None, tmp.path().to_path_buf());
        let mut watch = ConfigWatch::new(env, project);

        assert_eq!(loaded(&mut watch).passages["p"].body, "one");
        assert!(watch.poll().is_none());

        write(&flow, "steps: [{name: b, prompt: 'x {{prompt.p}}'}]\n");
        assert_eq!(loaded(&mut watch).config.workflow("flow").unwrap().steps[0].name, "b");
        write(&passage, "two\n");
        assert_eq!(loaded(&mut watch).passages["p"].body, "two");
        write(&home.join(".sakusen.yml"), "on_complete: none\n");
        assert_eq!(loaded(&mut watch).config.on_complete, "none");
        assert!(watch.poll().is_none());

        write(&flow, "steps: [\n");
        assert!(matches!(watch.poll(), Some(Err(_))));
        assert!(matches!(watch.poll(), Some(Err(_))), "a failure is retried");
        write(&flow, "steps: [{name: c, prompt: x}]\n");
        assert_eq!(loaded(&mut watch).config.workflow("flow").unwrap().steps[0].name, "c");
        assert!(watch.poll().is_none());
    }
}
