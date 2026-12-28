//! Prompt edits from the workflow screen, apart from the terminal the editor
//! runs in. Blocking I/O, on the render loop's thread.

use crate::app::{App, Effect, USE_YAML};
use crate::config_watch::ConfigWatch;
use config::edit::{self, Draft, SaveError, Saved, Target};

/// `e`: finds where the edit can be saved.
pub(crate) fn plan(app: &mut App, watch: &ConfigWatch, workflow: &str, target: &Target) -> Effect {
    match edit::plan(watch.env(), watch.root(), workflow, target) {
        Ok(plan) => app.edit_planned(plan),
        Err(e) => {
            app.edit_refused(&e);
            Effect::None
        }
    }
}

/// The editor returned: saves its text, or nothing when it failed.
pub(crate) fn edited(app: &mut App, watch: &mut ConfigWatch, draft: Box<Draft>, text: Result<String, String>) {
    match text {
        Ok(text) => save(app, watch, draft, text),
        Err(e) => app.fail(e),
    }
}

/// Saves `text` and shows the new prompt.
fn save(app: &mut App, watch: &mut ConfigWatch, draft: Box<Draft>, text: String) {
    match draft.save(watch.env(), &text) {
        Ok(Saved::Unchanged) => app.edit_unchanged(),
        Ok(Saved::Written(undo)) => app.edit_saved(&draft, undo),
        Err(e @ SaveError::Empty) => app.edit_failed(draft, text, format!("{e}; to remove it, discard and {USE_YAML}")),
        Err(e @ SaveError::Unsafe(_)) => app.edit_failed(draft, text, format!("{e}; discard and {USE_YAML}")),
        Err(e) => app.edit_failed(draft, text, e.to_string()),
    }
    watch.refresh(app);
}

/// `e` on an unsaved edit: the same text over a fresh plan. A failed plan keeps
/// the text.
pub(crate) fn reopen(app: &mut App, watch: &ConfigWatch) -> Effect {
    let Some(unsaved) = app.unsaved.take() else {
        return Effect::None;
    };
    let effect = match unsaved.draft.replan(watch.env()) {
        Ok(draft) => Effect::EditDraft { draft, text: unsaved.text.clone() },
        Err(e) => {
            app.edit_failed(unsaved.draft, unsaved.text, e.to_string());
            return Effect::None;
        }
    };
    // Kept until the editor returns, which it may do with an error.
    app.unsaved = Some(unsaved);
    effect
}

/// `u`: takes the last edit back.
pub(crate) fn undo(app: &mut App, watch: &mut ConfigWatch) {
    let Some(undo) = &app.undo else { return };
    match undo.revert() {
        Ok(()) => app.edit_undone(),
        Err(e) => app.fail(format!("cannot undo: {e}")),
    }
    watch.refresh(app);
}

/// `E`: finds the files that define the node.
pub(crate) fn locate(app: &mut App, workflow: &str, target: &Target) -> Effect {
    let files = app.config.as_ref().map(|c| edit::locations(c, workflow, target)).unwrap_or_default();
    app.yaml_located(files)
}
