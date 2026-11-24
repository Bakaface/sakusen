//! Fanout steps: one child task per published item or declared node, a parked parent, and the join.
//!
//! A fanout runs no agent. Children are durable tasks created through the daemon's create path
//! ([`Spawner`]); the parent parks at `awaiting-children` and the scheduler wakes it. Re-entry with
//! the step's record still `running` is a resume; any other entry is fresh.

use crate::prompt::Vars;
use crate::run::StepRun;
use config::{Fanout, Step};
use domain::fanout::{self as items, ChildState, Entry, Item};
use domain::text::quote;
use domain::task::Status;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use store::{DropSessions, Task};

/// One child a fanout asks the daemon to create.
#[derive(Debug, Clone)]
pub struct ChildSpec {
    pub parent_id: i64,
    pub workflow: String,
    pub input: String,
    pub title: String,
    /// The item slug or node name: the child's slug and origin item.
    pub item: String,
    /// The fanout step's name.
    pub step: String,
    /// The parent's branch under `merge: parent`; empty targets the base.
    pub target_branch: String,
    pub blocked_by: Vec<i64>,
    pub priority: String,
}

/// Creates a fanout child and returns its ID; the error is the cause.
pub type Spawner = Arc<dyn Fn(ChildSpec) -> Pin<Box<dyn Future<Output = Result<i64, String>> + Send>> + Send + Sync>;

/// How a fanout step's entry ended.
pub(crate) enum Outcome {
    /// The parent parked at `awaiting-children`.
    Suspended,
    /// The join was met; the aggregate becomes the step's context.
    Done(String),
}

/// A fanout step's run: the step and its error prefix.
struct Fan<'s, 'a> {
    sr: &'s StepRun<'a>,
    step: &'s Step,
    f: &'s Fanout,
    fresh: bool,
}

/// Runs a fanout step once: spawns what is due, retries what may be
/// retried, then parks or joins.
pub(crate) async fn run_step(sr: &StepRun<'_>, fresh: bool) -> Result<Outcome, String> {
    let step = sr.step;
    let Some(f) = step.fanout.as_ref() else {
        return Err(format!("fanout {}: step has no fanout block", quote(&step.name)));
    };
    let fan = Fan { sr, step, f, fresh };
    let depth = sr
        .ctx
        .store
        .fanout_depth(sr.task.id)
        .await
        .map_err(|e| fan.fail(&format!("failed to read fanout depth: {e}")))?;
    if depth >= items::MAX_FANOUT_DEPTH {
        return Err(fan.fail(&format!(
            "task is at fanout depth {depth}; nested fanouts are capped at depth {} (MaxFanoutDepth)",
            items::MAX_FANOUT_DEPTH
        )));
    }
    if f.is_nodes() { fan.run_nodes().await } else { fan.run_published().await }
}

fn child_state(c: &Task) -> ChildState {
    ChildState {
        id: c.id,
        status: c.status.as_str().to_owned(),
        completed: c.status == Status::Completed,
        context: c.context.clone(),
        error: c.error_message.clone(),
    }
}

impl Fan<'_, '_> {
    fn fail(&self, cause: &str) -> String {
        format!("fanout {}: {cause}", quote(&self.step.name))
    }

    fn id(&self) -> i64 {
        self.sr.task.id
    }

    async fn log(&self, text: &str) {
        if let Err(e) = self.sr.tlog.line(text).await {
            (self.sr.ctx.log)(&format!("Warning: failed to write task log for task #{}: {e}", self.id()));
        }
    }

    /// The step's children by item slug.
    async fn children(&self) -> Result<BTreeMap<String, Task>, String> {
        let list = self
            .sr
            .ctx
            .store
            .fanout_children(self.id(), Some(self.step.name.clone()))
            .await
            .map_err(|e| self.fail(&format!("failed to list children: {e}")))?;
        Ok(list
            .into_iter()
            .filter_map(|c| Some((c.fanout_origin.as_ref()?.item.clone(), c)))
            .collect())
    }

    /// The target of every child: the parent's branch under `merge: parent`, else the base.
    fn target(&self) -> Result<String, String> {
        if self.f.effective_merge() != "parent" {
            return Ok(String::new());
        }
        let t = self.sr.task;
        if !t.worktree {
            return Err(format!(
                "merge: parent: parent task #{} does not run in a worktree, so it has no branch to merge into",
                t.id
            ));
        }
        if t.branch.is_empty() {
            return Err(format!("merge: parent: parent task #{} has no branch yet", t.id));
        }
        Ok(t.branch.clone())
    }

    /// Renders a child's input: includes first, then placeholders.
    async fn render(&self, template: &str, vars: &Vars) -> Result<String, String> {
        let text = if config::prompts::has_include(template) {
            let (source, dirs) = (template.to_owned(), self.sr.cfg.prompt_dirs.clone());
            tokio::task::spawn_blocking(move || config::prompts::expand_includes(&source, &dirs))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r)?
        } else {
            template.to_owned()
        };
        let mut vars = vars.clone();
        self.sr.set_track_vars(&mut vars).await?;
        self.sr.fetch_task_refs(&mut vars, &text).await;
        Ok(crate::prompt::render(&text, &vars))
    }

    /// Spawns one child, reusing the one an identical spawn already made.
    async fn spawn(&self, spec: ChildSpec, what: &str) -> Result<Task, String> {
        let item = spec.item.clone();
        let spawned = match self.target() {
            Ok(target) => (self.sr.ctx.spawner)(ChildSpec { target_branch: target, ..spec }).await,
            Err(e) => Err(e),
        };
        let store = &self.sr.ctx.store;
        match spawned {
            Ok(id) => {
                (self.sr.ctx.log)(&format!(
                    "Task #{}: fanout {} spawned child #{id} for item {}",
                    self.id(),
                    quote(&self.step.name),
                    quote(&item)
                ));
                store
                    .get_task(id)
                    .await
                    .map_err(|e| self.fail(&format!("failed to read child #{id}: {e}")))
            }
            // The item identity admits one child: a lost race reuses it.
            Err(e) => match self.children().await?.remove(&item) {
                Some(existing) => Ok(existing),
                None => Err(self.fail(&format!("failed to spawn child for {what} {}: {e}", quote(&item)))),
            },
        }
    }

    /// Resets a failed child to pending through the full-retry path.
    async fn retry_child(&self, id: i64) -> Result<(), String> {
        self.sr
            .ctx
            .store
            .reset_for_retry(id, 0, None, DropSessions::All)
            .await
            .map_err(|e| self.fail(&format!("failed to retry child #{id}: {e}")))
    }

    /// Whether a failed child is retried now: always on a fresh entry, with its attempts zeroed; on
    /// a resume while its attempts are below `retries`, counting one.
    async fn take_attempt(&self, c: &Task, retries: i64) -> Result<bool, String> {
        let store = &self.sr.ctx.store;
        let attempts = if self.fresh {
            0
        } else if c.fanout_attempts < retries {
            c.fanout_attempts.saturating_add(1)
        } else {
            return Ok(false);
        };
        store
            .set_fanout_attempts(c.id, attempts)
            .await
            .map_err(|e| self.fail(&format!("failed to count attempt of child #{}: {e}", c.id)))?;
        Ok(true)
    }

    /// Parks the parent on `pending` children.
    async fn suspend(&self, pending: Vec<i64>, wake_any: bool, retried: usize, waiting: String) -> Result<Outcome, String> {
        if retried > 0 {
            self.log(&format!("=== fanout {}: retrying {retried} child task(s) ===", self.step.name)).await;
        }
        self.log(&format!("=== fanout {}: {waiting} ===", self.step.name)).await;
        (self.sr.ctx.log)(&format!(
            "Task #{} suspended at fanout {}: waiting on {} child task(s)",
            self.id(),
            quote(&self.step.name),
            pending.len()
        ));
        self.sr
            .ctx
            .store
            .suspend_for_children(self.id(), pending, wake_any)
            .await
            .map_err(|e| self.fail(&format!("failed to record waits: {e}")))?;
        Ok(Outcome::Suspended)
    }

    /// A `from:` fanout.
    async fn run_published(&self) -> Result<Outcome, String> {
        let (f, step) = (self.f, &self.step.name);
        let list = self
            .sr
            .ctx
            .store
            .published_items(self.id(), f.from.clone())
            .await
            .map_err(|e| self.fail(&format!("failed to read items published by step {}: {e}", quote(&f.from))))?;
        if list.is_empty() {
            if f.allow_empty {
                self.log(&format!(
                    "=== fanout {step}: step {} published no items (allow_empty), nothing to spawn ===",
                    f.from
                ))
                .await;
                return Ok(Outcome::Done(items::empty_aggregate(step)));
            }
            return Err(self.fail(&format!("step {} published no items", quote(&f.from))));
        }
        let policy = f.effective_require();
        let required = f.required_count(list.len());
        if required > list.len() {
            return Err(self.fail(&format!("require {policy} exceeds the {} published item(s)", list.len())));
        }
        let mut children = self.children().await?;
        let base = self.sr.vars().await;
        let order = items::topo_order(&list);
        for &i in &order {
            let Some(it) = list.get(i) else { continue };
            if children.contains_key(&it.slug) {
                continue;
            }
            let mut vars = base.clone();
            vars.set("item.input", it.input.clone());
            vars.set("item.slug", it.slug.clone());
            vars.set("item.title", it.title.clone());
            vars.set("item.index", i.saturating_add(1).to_string());
            let input = self
                .render(f.effective_input(), &vars)
                .await
                .map_err(|e| self.fail(&format!("input for item {}: {e}", quote(&it.slug))))?;
            let blocked_by = it.needs.iter().filter_map(|n| children.get(n).map(|c| c.id)).collect();
            let spec = ChildSpec {
                parent_id: self.id(),
                workflow: f.workflow.clone(),
                input,
                title: if it.title.is_empty() { it.slug.clone() } else { it.title.clone() },
                item: it.slug.clone(),
                step: step.clone(),
                target_branch: String::new(),
                blocked_by,
                priority: self.sr.task.priority.clone(),
            };
            let child = self.spawn(spec, "item").await?;
            children.insert(it.slug.clone(), child);
        }

        let retried = self.retry_published(&list, &order, &children).await?;
        if retried > 0 {
            children = self.children().await?;
        }
        let pending: Vec<i64> = list
            .iter()
            .filter_map(|it| children.get(&it.slug))
            .filter(|c| !c.status.is_terminal())
            .map(|c| c.id)
            .collect();
        if !pending.is_empty() {
            let waiting = format!("waiting on {} of {} child task(s)", pending.len(), list.len());
            return self.suspend(pending, false, retried, waiting).await;
        }

        let mut entries = Vec::with_capacity(list.len());
        let mut failed = Vec::new();
        let mut completed = 0_usize;
        for it in &list {
            match children.get(&it.slug) {
                Some(c) => {
                    if c.status == Status::Completed {
                        completed = completed.saturating_add(1);
                    } else {
                        failed.push(format!("{} #{}", it.slug, c.id));
                    }
                    entries.push((it.slug.clone(), Entry::Child(child_state(c))));
                }
                None => {
                    failed.push(format!("{} (not spawned)", it.slug));
                    entries.push((it.slug.clone(), Entry::NotSpawned));
                }
            }
        }
        let summary = format!("{completed}/{} children completed (require {policy})", list.len());
        self.log(&format!("=== fanout {step}: {summary} ===")).await;
        if completed < required {
            return Err(self.fail(&format!("{summary}; failed: {}", failed.join(", "))));
        }
        Ok(Outcome::Done(items::aggregate(step, policy, &entries)))
    }

    /// Resets the failed children due a retry, blockers first; a child cascade-failed by a retried
    /// blocker goes back with it at no cost. Returns how many were reset.
    async fn retry_published(&self, list: &[Item], order: &[usize], children: &BTreeMap<String, Task>) -> Result<usize, String> {
        let mut retry: BTreeSet<i64> = BTreeSet::new();
        let mut cascaded: Vec<&Task> = Vec::new();
        for it in list {
            let Some(c) = children.get(&it.slug) else { continue };
            if c.status != Status::Failed {
                continue;
            }
            if !self.fresh && c.error_message.starts_with(items::CASCADE_FAILURE_PREFIX) {
                cascaded.push(c);
                continue;
            }
            if self.take_attempt(c, self.f.retries).await? {
                retry.insert(c.id);
            }
        }
        let mut changed = true;
        while changed {
            changed = false;
            for c in &cascaded {
                if !retry.contains(&c.id) && c.blocked_by.iter().any(|b| retry.contains(b)) {
                    retry.insert(c.id);
                    changed = true;
                }
            }
        }
        let mut n = 0_usize;
        for &i in order {
            let Some(c) = list.get(i).and_then(|it| children.get(&it.slug)) else { continue };
            if retry.contains(&c.id) {
                self.retry_child(c.id).await?;
                n = n.saturating_add(1);
            }
        }
        Ok(n)
    }

    /// A `nodes:` fanout.
    async fn run_nodes(&self) -> Result<Outcome, String> {
        let (f, step) = (self.f, &self.step.name);
        let store = &self.sr.ctx.store;
        let nodes = &f.nodes;
        let list = f.node_items();
        let policy = f.effective_require();
        let required = f.required_count(nodes.len());
        if required > nodes.len() {
            return Err(self.fail(&format!("require {policy} exceeds the {} declared node(s)", nodes.len())));
        }
        let order = items::topo_order(&list);
        let mut children = self.children().await?;

        let mut retried = 0_usize;
        for &i in &order {
            let Some(n) = nodes.get(i) else { continue };
            let Some(c) = children.get(&n.name) else { continue };
            if c.status == Status::Failed && self.take_attempt(c, f.node_retries(n)).await? {
                self.retry_child(c.id).await?;
                retried = retried.saturating_add(1);
            }
        }
        if retried > 0 {
            children = self.children().await?;
        }

        // A completed node's context is a step record of the parent; any other node has none.
        for n in nodes {
            match children.get(&n.name) {
                Some(c) if c.status == Status::Completed => {
                    let record = async {
                        store.start_step(self.id(), n.name.clone()).await?;
                        store.complete_step(self.id(), n.name.clone(), Some(c.context.clone())).await
                    };
                    record
                        .await
                        .map_err(|e| self.fail(&format!("failed to record node {}: {e}", quote(&n.name))))?;
                }
                _ => store
                    .delete_steps(self.id(), vec![n.name.clone()])
                    .await
                    .map_err(|e| self.fail(&format!("failed to clear node {}: {e}", quote(&n.name))))?,
            }
        }

        // Retries ran above, so a terminal non-completed child failed for good.
        let failed_for_good = |c: Option<&Task>| c.is_some_and(|c| c.status.is_terminal() && c.status != Status::Completed);
        let mut skipped: BTreeMap<String, String> = BTreeMap::new();
        let mut ready = Vec::new();
        let mut waiting = 0_usize;
        for &i in &order {
            let Some(n) = nodes.get(i) else { continue };
            if children.contains_key(&n.name) {
                continue;
            }
            let mut all_done = true;
            for need in &n.needs {
                if skipped.contains_key(need) || failed_for_good(children.get(need)) {
                    skipped.insert(n.name.clone(), need.clone());
                    break;
                }
                if children.get(need).is_none_or(|c| c.status != Status::Completed) {
                    all_done = false;
                }
            }
            if skipped.contains_key(&n.name) {
                continue;
            }
            if all_done {
                ready.push(i);
            } else {
                waiting = waiting.saturating_add(1);
            }
        }

        if !ready.is_empty() {
            // The contexts of completed nodes are now step records.
            let base = self.sr.vars().await;
            for i in ready {
                let Some(n) = nodes.get(i) else { continue };
                let mut vars = base.clone();
                vars.set("item.input", String::new());
                vars.set("item.slug", n.name.clone());
                vars.set("item.title", n.name.clone());
                vars.set("item.index", i.saturating_add(1).to_string());
                let input = self
                    .render(&n.input, &vars)
                    .await
                    .map_err(|e| self.fail(&format!("input for node {}: {e}", quote(&n.name))))?;
                let spec = ChildSpec {
                    parent_id: self.id(),
                    workflow: f.node_workflow(n),
                    input,
                    title: n.name.clone(),
                    item: n.name.clone(),
                    step: step.clone(),
                    target_branch: String::new(),
                    blocked_by: Vec::new(),
                    priority: self.sr.task.priority.clone(),
                };
                let child = self.spawn(spec, "node").await?;
                children.insert(n.name.clone(), child);
            }
        }

        let pending: Vec<i64> = nodes
            .iter()
            .filter_map(|n| children.get(&n.name))
            .filter(|c| !c.status.is_terminal())
            .map(|c| c.id)
            .collect();
        if !pending.is_empty() || waiting > 0 {
            let text = format!(
                "waiting on {} child task(s), {waiting} of {} node(s) not yet spawned",
                pending.len(),
                nodes.len()
            );
            return self.suspend(pending, true, retried, text).await;
        }

        let mut entries = Vec::with_capacity(nodes.len());
        let mut failed = Vec::new();
        let mut completed = 0_usize;
        for n in nodes {
            let entry = match children.get(&n.name) {
                None => {
                    failed.push(format!("{} (skipped)", n.name));
                    skipped.get(&n.name).map_or(Entry::NotSpawned, |need| Entry::Skipped(need.clone()))
                }
                Some(c) => {
                    if c.status == Status::Completed {
                        completed = completed.saturating_add(1);
                    } else {
                        failed.push(format!("{} #{}", n.name, c.id));
                    }
                    Entry::Child(child_state(c))
                }
            };
            entries.push((n.name.clone(), entry));
        }
        let summary = format!("{completed}/{} nodes completed (require {policy})", nodes.len());
        self.log(&format!("=== fanout {step}: {summary} ===")).await;
        if completed < required {
            return Err(self.fail(&format!("{summary}; failed: {}", failed.join(", "))));
        }
        Ok(Outcome::Done(items::aggregate(step, policy, &entries)))
    }
}

/// The source check after a headless step: a step a fanout reads from must have published, unless
/// that fanout sets `allow_empty`; the first such fanout is named.
pub(crate) async fn check_source(sr: &StepRun<'_>) -> Result<(), String> {
    let consumers = sr.workflow.fanout_consumers(&sr.step.name);
    let Some(strict) = consumers.iter().find(|s| s.fanout.as_ref().is_some_and(|f| !f.allow_empty)) else {
        return Ok(());
    };
    let published = sr
        .ctx
        .store
        .published_items(sr.task.id, sr.step.name.clone())
        .await
        .map_err(|e| e.to_string())?;
    if published.is_empty() {
        return Err(format!(
            "step {} completed without publishing items for fanout {}",
            quote(&sr.step.name),
            quote(&strict.name)
        ));
    }
    Ok(())
}
