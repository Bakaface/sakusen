//! Edits from the workflow screen, apart from the terminal the editor
//! runs in. Blocking I/O, on the render loop's thread.

use crate::app::{App, Effect, Job, NewText, STAND_IN, USE_YAML, Unwritten};
use crate::config_watch::ConfigWatch;
use config::edit::{self, Body, Change, Creation, Dest, Draft, Field, NewWorkflow, SaveError, Saved, Target};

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
    let replanned = match &unsaved.what {
        Unwritten::Prompt(draft) => {
            draft.replan(watch.env()).map(|draft| Effect::EditDraft { draft, text: unsaved.text.clone() })
        }
        Unwritten::New(NewText::Step { dest, name, agent }) => dest.replan(watch.env()).map(|dest| {
            let what = NewText::Step { dest, name: name.clone(), agent: agent.clone() };
            Effect::WriteText { what, text: unsaved.text.clone() }
        }),
        Unwritten::New(what) => Ok(Effect::WriteText { what: what.clone(), text: unsaved.text.clone() }),
    };
    let effect = match replanned {
        Ok(effect) => effect,
        Err(e) => {
            match unsaved.what {
                Unwritten::Prompt(draft) => app.edit_failed(draft, unsaved.text, e.to_string()),
                Unwritten::New(what) => app.text_failed(what, unsaved.text, e.to_string()),
            }
            return Effect::None;
        }
    };
    // Kept until the editor returns, which it may do with an error.
    app.unsaved = Some(unsaved);
    effect
}

/// `u`: takes the last edit back.
pub(crate) fn undo(app: &mut App, watch: &mut ConfigWatch) {
    let Some(last) = &app.undo else { return };
    match last.undo.revert() {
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

/// Performs one step of changing or creating a workflow.
pub(crate) fn build(app: &mut App, watch: &mut ConfigWatch, job: Job) -> Effect {
    match job {
        Job::Place { workflow, target, action } => {
            return match edit::place(watch.env(), watch.root(), &workflow, &target, action) {
                Ok(plan) => app.placed(plan),
                Err(e) => {
                    app.edit_refused(&e);
                    Effect::None
                }
            };
        }
        Job::SetFields(changes) => return set_fields(app, watch, &changes),
        Job::TryStep { dest, name, agent } => {
            let tried = dest.add(&name, agent.as_deref(), STAND_IN).and_then(|c| c.check(watch.env()));
            match tried {
                Ok(()) => return Effect::WriteText { what: NewText::Step { dest, name, agent }, text: String::new() },
                Err(e) => app.build_failed(&e),
            }
        }
        Job::TryRemove(dest) => match dest.remove(watch.env()) {
            Ok(change) => {
                let valid = change.check(watch.env()).map_err(|e| e.to_string());
                return app.remove_found(dest.name(), Box::new(change), valid);
            }
            Err(e) => app.build_failed(&e),
        },
        Job::Move(dest) => match dest.shift(watch.env()) {
            Ok(change) => save_change(app, watch, change, &format!("moved {} in", domain::text::quote(dest.name()))),
            Err(e) => app.build_failed(&e),
        },
        Job::Save { change, done } => save_change(app, watch, *change, &done),
        Job::StartCreation(current) => match Creation::start(watch.env(), watch.root(), &current) {
            Ok(creation) => return app.creation_started(Box::new(creation)),
            Err(e) => app.edit_refused(&e),
        },
        Job::NameWorkflow { flow, name } => match flow.creation.check_name(watch.env(), flow.tier, &name) {
            Ok(()) => return app.workflow_named(flow, name),
            Err(e) => app.name_refused(e),
        },
        Job::TryWorkflow { creation, new } => match creation.plan(watch.env(), &new) {
            Ok(planned) => return app.workflow_planned(creation, new, planned),
            Err(e) => app.build_failed(&e),
        },
        Job::CreateWorkflow(planned) => {
            let (name, tier) = (planned.name().to_owned(), planned.tier());
            match planned.save(watch.env()) {
                Ok(undo) => app.workflow_created(&name, undo, tier),
                Err(e) => app.build_failed(&e),
            }
            watch.refresh(app);
        }
    }
    Effect::None
}

/// Saves `change` and selects the node it is about.
fn save_change(app: &mut App, watch: &mut ConfigWatch, change: Change, done: &str) {
    let (select, tier) = (change.select().cloned(), change.tier());
    match change.save(watch.env()) {
        Ok(undo) => {
            app.build_saved(done, undo, tier);
            if let (Some(target), Some(v)) = (select, &mut app.workflow_view) {
                v.expect(target);
            }
        }
        Err(e) => app.build_failed(&e),
    }
    watch.refresh(app);
}

/// Saves the form's changes. A rename that something refers to, or that other
/// projects may refer to, asks first.
fn set_fields(app: &mut App, watch: &mut ConfigWatch, changes: &[(Field, Option<String>)]) -> Effect {
    let Some(form) = &app.workflow_form else { return Effect::None };
    let dest = form.dest.clone();
    let done = format!("saved {} to", domain::text::quote(dest.name()));
    let env = watch.env();
    let alone = match dest.set(env, changes, false) {
        Ok(alone) => alone,
        Err(e) => {
            app.build_failed(&e);
            return Effect::None;
        }
    };
    let global = dest.tier() == config::Tier::Global;
    let renames = changes.iter().any(|(field, _)| *field == Field::Name);
    if alone.references().is_empty() && !(global && renames) {
        save_change(app, watch, alone, &done);
        return Effect::None;
    }
    let references = alone.references().to_vec();
    let checked = |change: Result<Change, SaveError>| {
        let change = change.and_then(|c| c.check(env).map(|()| c));
        change.map(Box::new).map_err(|e| e.to_string())
    };
    let (update, alone) = (checked(dest.set(env, changes, true)), checked(Ok(alone)));
    app.rename_found(dest.name(), &references, update, alone, global)
}

/// The editor returned with a new step's prompt.
pub(crate) fn written(app: &mut App, watch: &mut ConfigWatch, what: NewText, text: Result<String, String>) {
    let text = match text {
        Ok(text) => text,
        Err(e) => return app.fail(e),
    };
    if text.trim().is_empty() {
        return app.nothing_written();
    }
    match what {
        NewText::Step { dest, name, agent } => add_step(app, watch, dest, name, agent, text),
        NewText::Workflow { creation, new, notices } => create_workflow(app, watch, creation, new, notices, text),
    }
    watch.refresh(app);
}

fn add_step(app: &mut App, watch: &ConfigWatch, dest: Box<Dest>, name: String, agent: Option<String>, text: String) {
    let change = dest.add(&name, agent.as_deref(), &text);
    let select = change.as_ref().ok().and_then(|c| c.select().cloned());
    match change.and_then(|c| c.save(watch.env())) {
        Ok(undo) => {
            app.build_saved(&format!("added {} to", domain::text::quote(&name)), undo, dest.tier());
            if let (Some(target), Some(v)) = (select, &mut app.workflow_view) {
                v.expect(target);
            }
        }
        Err(e) => app.text_failed(NewText::Step { dest, name, agent }, text, e.to_string()),
    }
}

fn create_workflow(
    app: &mut App,
    watch: &ConfigWatch,
    creation: Box<Creation>,
    mut new: NewWorkflow,
    notices: Vec<String>,
    text: String,
) {
    if let Body::Blank { prompt, .. } = &mut new.body {
        prompt.clone_from(&text);
    }
    let failed = |notices, e: String| (NewText::Workflow { creation: creation.clone(), new: new.clone(), notices }, e);
    let (what, error) = match creation.plan(watch.env(), &new) {
        // Only what was confirmed is written.
        Ok(planned) if planned.notices() != notices.as_slice() => {
            let now = planned.notices().to_vec();
            let error = format!("creating it now has other effects; e, then saving, accepts them. {}", now.join(" "));
            failed(now, error)
        }
        Ok(planned) => {
            let (name, tier) = (planned.name().to_owned(), planned.tier());
            match planned.save(watch.env()) {
                Ok(undo) => return app.workflow_created(&name, undo, tier),
                Err(e) => failed(notices, e.to_string()),
            }
        }
        Err(e) => failed(notices, e.to_string()),
    };
    app.text_failed(what, text, error);
}
