//! A workflow definition submitted with a task (`workflow_yaml`):
//! decoded, compiled and given every check a named workflow gets,
//! with every problem reported.
//!
//! Each problem carries a kind, a path and a line. The checks shared with named
//! workflows locate what they find; a problem with no path of its own sits at
//! line 1 of the whole document.

use crate::file::{StepEntry, WorkflowBody};
use crate::resolved::Config;
use crate::submitted_tree::{Node, closest_match, line_for_path, under_removed, walk};
use crate::workflow::Workflow;
use domain::text::quote;
use serde::Serialize;

/// Starts the workflow name of every task-owned submitted definition.
pub const DYNAMIC_PREFIX: &str = "dynamic:";

/// Whether `name` is in the submitted-definition namespace.
pub fn is_dynamic_name(name: &str) -> bool {
    name.starts_with(DYNAMIC_PREFIX)
}

/// The name a submitted definition is checked under; messages never show it.
const CHECK_NAME: &str = "dynamic";

/// One problem with a submitted definition. Field order is the JSON output
/// order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    /// Dotted path with `[i]` list indexes; empty for the whole document.
    pub path: String,
    /// 1-based line.
    pub line: usize,
    pub kind: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub did_you_mean: String,
    #[serde(rename = "valid_values", skip_serializing_if = "Vec::is_empty")]
    pub valid_values: Vec<String>,
}

impl Issue {
    /// A named-workflow check's problem, without the workflow's name and
    /// with its suggestion.
    fn from_located(l: crate::check::Located) -> Issue {
        let issue = Issue::new(l.kind, &l.path, unnamed(&l.message));
        if l.value.is_empty() { issue } else { issue.suggest(&l.value, l.candidates, false) }
    }

    fn new(kind: &'static str, path: &str, message: String) -> Issue {
        Issue {
            path: path.to_owned(),
            line: 0,
            kind,
            message,
            value: String::new(),
            did_you_mean: String::new(),
            valid_values: Vec::new(),
        }
    }

    /// Records the offending value and its suggestion; with `list` the
    /// message ends with every candidate, else with the suggestion.
    fn suggest(mut self, value: &str, candidates: Vec<String>, list: bool) -> Issue {
        let candidates: Vec<String> = candidates.into_iter().filter(|c| !c.is_empty()).collect();
        let closest = closest_match(value, &candidates);
        if list && !candidates.is_empty() {
            self.message.push_str(&format!("; known: {}", candidates.join(", ")));
        } else if !closest.is_empty() {
            self.message.push_str(&format!("; did you mean {}?", quote(&closest)));
        }
        self.value = value.to_owned();
        self.did_you_mean = closest;
        self.valid_values = candidates;
        self
    }

    /// `<path> (line <n>): <message>`, leaving out the unknown parts of the
    /// location.
    pub fn render(&self) -> String {
        located(&self.path, self.line, &self.message)
    }
}

/// A non-fatal finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Warning {
    pub severity: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub line: usize,
}

impl Warning {
    /// `<path> (line <n>): <message>`, leaving out the unknown parts of the
    /// location (`Diagnostic.Located`).
    pub fn render(&self) -> String {
        located(&self.path, self.line, &self.message)
    }
}

/// `<path> (line <n>): <message>`, leaving out the unknown parts of the
/// location.
fn located(path: &str, line: usize, message: &str) -> String {
    match (path.is_empty(), line > 0) {
        (false, true) => format!("{path} (line {line}): {message}"),
        (false, false) => format!("{path}: {message}"),
        (true, true) => format!("line {line}: {message}"),
        (true, false) => message.to_owned(),
    }
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// The result of checking a submitted definition.
#[derive(Debug, Clone, Default)]
pub struct Checked {
    /// Set exactly when `errors` is empty.
    pub workflow: Option<Workflow>,
    /// Every fatal problem, sorted by line then path.
    pub errors: Vec<Issue>,
    pub warnings: Vec<Warning>,
}

/// The rejection of a definition with `issues`.
pub fn invalid_message(issues: &[Issue]) -> String {
    let mut out = format!("workflow_yaml is invalid ({} error(s)):", issues.len());
    for issue in issues {
        out.push('\n');
        out.push_str(&issue.render());
    }
    out
}

/// Compiles `text` against the project's merged `cfg`. The workflow comes
/// back named `name`, hidden, with its prompt includes unexpanded.
pub fn compile_submitted(cfg: &Config, text: &str, name: &str) -> Result<Workflow, Vec<Issue>> {
    let checked = check_submitted(cfg, text, name);
    checked.workflow.ok_or(checked.errors)
}

/// Checks `text` against the project's merged `cfg`, reporting every
/// problem and warning in one pass.
pub fn check_submitted(cfg: &Config, text: &str, name: &str) -> Checked {
    let syntax_only = |issue: Issue| Checked { errors: vec![issue], ..Checked::default() };
    if let Err(issue) = decode_shape(text) {
        return syntax_only(*issue);
    }
    let root = match crate::yaml::decode_all_repeated_keys::<Node>(text).map(|docs| docs.into_iter().next()) {
        Ok(Some(root)) => root,
        Ok(None) => return syntax_only(syntax(crate::messages::DYN_EMPTY.to_owned(), 1)),
        Err(e) => return syntax_only(syntax_error(&e.to_string())),
    };
    let walked = walk(&root);
    let mut fatal: Vec<Issue> = walked
        .errors
        .iter()
        .map(|r| Issue {
            path: r.path.clone(),
            line: r.line,
            kind: r.kind,
            message: r.message.clone(),
            value: r.value.clone(),
            did_you_mean: r.did_you_mean.clone(),
            valid_values: r.valid_values.clone(),
        })
        .collect();
    // What the walk rejected leaves the document, so the rest still decodes and
    // is checked.
    let pruned;
    let decoded = if walked.errors.is_empty() && walked.removed.is_empty() {
        text
    } else {
        pruned = crate::submitted_tree::pruned_text(&root, &walked.removed);
        pruned.as_str()
    };
    let body = match crate::yaml::decode_first::<WorkflowBody>(decoded) {
        Ok(Some(body)) => body,
        Ok(None) => return syntax_only(syntax(crate::messages::DYN_EMPTY.to_owned(), 1)),
        // A shape the walk already rejected also fails the typed decode;
        // report the walk's located errors alone.
        Err(e) => {
            if fatal.is_empty() {
                fatal.push(syntax_error(&e.to_string()));
            }
            return Checked { errors: finish(fatal, &root), ..Checked::default() };
        }
    };
    let mut semantic: Vec<Issue> = Vec::new();
    let steps = body.steps.as_deref().unwrap_or_default();
    if steps.is_empty() {
        semantic.push(Issue::new("missing_steps", "steps", crate::messages::DYN_MISSING_STEPS.to_owned()));
    }
    for (i, entry) in steps.iter().enumerate() {
        if let StepEntry::Ref(step) = entry {
            semantic.push(Issue::new(
                "step_ref",
                &format!("steps[{i}]"),
                format!(
                    "bare step reference {} is not allowed: a dynamic workflow has no base workflow to merge from, so define the step inline",
                    quote(step)
                ),
            ));
        }
    }
    if !semantic.is_empty() {
        fatal.extend(semantic.into_iter().filter(|i| !under_removed(&i.path, &walked.removed)));
        return Checked { errors: finish(fatal, &root), ..Checked::default() };
    }
    let mut wf = Workflow::compile(CHECK_NAME.to_owned(), &body);
    wf.source = String::new();
    semantic.extend(named_checks(cfg, &wf));
    fatal.extend(semantic.into_iter().filter(|i| !under_removed(&i.path, &walked.removed)));
    let errors = finish(fatal, &root);
    let warnings = warnings(cfg, &wf, &root);
    if !errors.is_empty() {
        return Checked { workflow: None, errors, warnings };
    }
    wf.name = name.to_owned();
    wf.hidden = true;
    Checked { workflow: Some(wf), errors, warnings }
}

/// The checks a named workflow gets, each with its kind and path.
fn named_checks(cfg: &Config, wf: &Workflow) -> Vec<Issue> {
    let mut out: Vec<Issue> = Vec::new();
    if let Some((path, message)) = crate::routines::pin_issue_at("workflow", CHECK_NAME, &wf.pins) {
        out.push(Issue::new("pins", path, unnamed(&message)));
    }
    out.extend(crate::check::kinded_workflow_issues(wf).into_iter().map(Issue::from_located));
    out.extend(cfg.check_workflow_retries(wf).err().map(|m| Issue::new("retry", "", unnamed(&m))));
    let unknown = unknown_agents(cfg, wf);
    let any_unknown = !unknown.is_empty();
    out.extend(unknown);
    // The named check stops at its first problem; with an unknown agent
    // reported above, that problem is the same one.
    if !any_unknown && let Err(issue) = crate::agents::workflow_ref_issue_at(cfg, wf) {
        out.push(Issue::from_located(issue));
    }
    for (i, step) in wf.steps.iter().enumerate() {
        if let Some(f) = &step.fanout {
            for mut issue in crate::fanout_check::target_issues(cfg, wf, step, f) {
                issue.path = format!("steps[{i}].{}", issue.path);
                out.push(Issue::from_located(issue));
            }
        }
    }
    out.extend(include_issues(cfg, wf));
    out
}

/// Every failing `{{prompt.<name>}}` include, each on its own, with a
/// suggestion from the passages on disk when it was not found.
fn include_issues(cfg: &Config, wf: &Workflow) -> Vec<Issue> {
    let mut fields: Vec<(String, &str)> = vec![("summarizer_prompt".to_owned(), wf.summarizer_prompt.as_str())];
    for (i, s) in wf.steps.iter().enumerate() {
        let at = format!("steps[{i}]");
        fields.push((format!("{at}.prompt"), s.written_prompt()));
        fields.push((format!("{at}.summarization_prompt"), s.summarization_prompt.as_str()));
        for (j, b) in s.parallel.iter().flat_map(|p| p.branches.iter()).enumerate() {
            let at = format!("{at}.parallel.branches[{j}]");
            fields.push((format!("{at}.prompt"), b.written_prompt()));
            fields.push((format!("{at}.summarization_prompt"), b.summarization_prompt.as_str()));
        }
    }
    let mut known: Option<Vec<String>> = None;
    let mut out = Vec::new();
    for (path, text) in fields {
        for (message, missing) in crate::prompts::include_issues(text, &cfg.prompt_dirs) {
            let issue = Issue::new("prompt_include", &path, message);
            out.push(match missing {
                Some(name) => {
                    let names = known.get_or_insert_with(|| crate::prompts::passage_names(&cfg.prompt_dirs));
                    issue.suggest(&name, names.clone(), false)
                }
                None => issue,
            });
        }
    }
    out
}

/// Every agent reference that resolves to nothing, with the registry as its
/// known values. A reference whose modifiers are wrong reports that instead.
fn unknown_agents(cfg: &Config, wf: &Workflow) -> Vec<Issue> {
    let known: Vec<String> = cfg.agents.keys().cloned().collect();
    let mut refs: Vec<(String, &str)> = vec![("agent".to_owned(), wf.agent.as_str())];
    for (i, s) in wf.steps.iter().enumerate() {
        refs.push((format!("steps[{i}].agent"), s.agent.as_str()));
        for (j, b) in s.parallel.iter().flat_map(|p| p.branches.iter()).enumerate() {
            refs.push((format!("steps[{i}].parallel.branches[{j}].agent"), b.agent.as_str()));
        }
    }
    refs.into_iter()
        .filter(|(_, slug)| !slug.is_empty() && cfg.resolve_agent(slug).is_none())
        .map(|(path, slug)| match crate::agents::modifier_issue(cfg, slug) {
            Some(message) => {
                let mut issue = Issue::new("agent", &path, message);
                slug.clone_into(&mut issue.value);
                issue
            }
            None => Issue::new("unknown_agent", &path, format!("unknown agent {}", quote(slug)))
                .suggest(slug, known.clone(), true),
        })
        .collect()
}

/// The warnings of a definition: placeholders naming no step, and a
/// `worktree: false` pin under `on_complete: merge`.
fn warnings(cfg: &Config, wf: &Workflow, root: &Node) -> Vec<Warning> {
    let mut out = Vec::new();
    let mut add = |path: String, message: String| {
        let line = line_for_path(root, &path);
        out.push(Warning { severity: "warning", message, path, line });
    };
    let known = wf.all_step_names();
    let mut fields: Vec<(String, &str)> = vec![("summarizer_prompt".to_owned(), wf.summarizer_prompt.as_str())];
    for (i, s) in wf.steps.iter().enumerate() {
        let at = format!("steps[{i}]");
        fields.push((format!("{at}.prompt"), s.written_prompt()));
        fields.push((format!("{at}.summarization_prompt"), s.summarization_prompt.as_str()));
        for (j, b) in s.parallel.iter().flat_map(|p| p.branches.iter()).enumerate() {
            let at = format!("{at}.parallel.branches[{j}]");
            fields.push((format!("{at}.prompt"), b.written_prompt()));
            fields.push((format!("{at}.summarization_prompt"), b.summarization_prompt.as_str()));
        }
    }
    for (path, text) in fields {
        let text = if crate::prompts::has_include(text) {
            match crate::prompts::expand_includes(text, &cfg.prompt_dirs) {
                Ok(t) => t,
                Err(_) => continue,
            }
        } else {
            text.to_owned()
        };
        let mut reported: Vec<&str> = Vec::new();
        for name in crate::fanout_check::step_refs(&text) {
            let step = name.strip_suffix(".output").unwrap_or(name);
            if known.iter().any(|k| k == step) || reported.contains(&name) {
                continue;
            }
            reported.push(name);
            let mut message = crate::messages::dyn_unknown_step_ref(&format!("{{{{steps.{name}}}}}"));
            let closest = closest_match(step, &known);
            if !closest.is_empty() {
                message.push_str(&format!("; did you mean {}?", quote(&closest)));
            }
            add(path.clone(), message);
        }
    }
    if wf.pins.worktree == Some(false) {
        let on_complete = if wf.on_complete.is_empty() { cfg.on_complete.as_str() } else { wf.on_complete.as_str() };
        if on_complete == "merge" {
            add("worktree".to_owned(), crate::messages::DYN_NO_WORKTREE_MERGE.to_owned());
        }
    }
    out.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.path.cmp(&b.path)));
    out
}

/// Drops repeats, fills each missing line from its path, and sorts by
/// line then path.
fn finish(errors: Vec<Issue>, root: &Node) -> Vec<Issue> {
    let mut out: Vec<Issue> = Vec::new();
    for mut e in errors {
        if out.iter().any(|o| o.path == e.path && o.message == e.message) {
            continue;
        }
        if e.line == 0 {
            e.line = line_for_path(root, &e.path);
        }
        out.push(e);
    }
    out.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.path.cmp(&b.path)));
    out
}

fn syntax(message: String, line: usize) -> Issue {
    let mut issue = Issue::new("syntax", "", message);
    issue.line = line;
    issue
}

/// A parser error at the line its text names, else line 1. The parser's
/// `<message> at line <n>, column <c>` reads `yaml: line <n>: <message>`.
fn syntax_error(message: &str) -> Issue {
    if let Some((text, at)) = message.rsplit_once(" at line ")
        && let Some((line, column)) = at.split_once(", column ")
        && let Ok(n) = line.parse::<usize>()
        && column.chars().all(|c| c.is_ascii_digit())
        && n > 0
    {
        return syntax(format!("yaml: line {n}: {text}"), n);
    }
    let line = message
        .match_indices("line ")
        .find_map(|(at, _)| {
            let rest = message.get(at.saturating_add(5)..)?;
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<usize>().ok().filter(|n| *n > 0)
        })
        .unwrap_or(1);
    syntax(message.to_owned(), line)
}

/// The rules on the whole document.
fn decode_shape(text: &str) -> Result<(), Box<Issue>> {
    let docs: Vec<root_shape::Root> =
        crate::yaml::decode_all_repeated_keys(text).map_err(|e| Box::new(syntax_error(&e.to_string())))?;
    match docs.len() {
        0 => return Err(Box::new(syntax(crate::messages::DYN_EMPTY.to_owned(), 1))),
        1 => {}
        _ => {
            return Err(Box::new(syntax(
                "expected a single YAML document, found more than one".to_owned(),
                second_document_line(text),
            )));
        }
    }
    match docs.first() {
        Some(root_shape::Root::Mapping) => Ok(()),
        _ => Err(Box::new(syntax("workflow document must be a mapping with a `steps:` list".to_owned(), 1))),
    }
}

/// The line the second document starts on: its `---` marker.
fn second_document_line(text: &str) -> usize {
    let mut seen_content = false;
    for (i, line) in text.lines().enumerate() {
        if line.starts_with("---") && seen_content {
            return i.saturating_add(1);
        }
        if !line.trim().is_empty() && !line.trim_start().starts_with('#') && !line.starts_with("---") {
            seen_content = true;
        }
    }
    1
}

/// Drops the check name from a named-workflow message: `workflow
/// "dynamic": ` or `workflow "dynamic" ` at the start.
fn unnamed(message: &str) -> String {
    let named = format!("workflow {}", quote(CHECK_NAME));
    match message.strip_prefix(&named) {
        Some(rest) => rest.strip_prefix(": ").or_else(|| rest.strip_prefix(' ')).unwrap_or(rest).to_owned(),
        None => message.to_owned(),
    }
}

/// The shape of a document root, without decoding its content.
mod root_shape {
    use serde::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
    use std::fmt;

    pub(super) enum Root {
        Mapping,
        Other,
    }

    impl<'de> Deserialize<'de> for Root {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Root, D::Error> {
            d.deserialize_any(RootVisitor)
        }
    }

    struct RootVisitor;

    impl<'de> Visitor<'de> for RootVisitor {
        type Value = Root;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a YAML node")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Root, A::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(Root::Mapping)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Root, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(Root::Other)
        }
        fn visit_bool<E: de::Error>(self, _: bool) -> Result<Root, E> {
            Ok(Root::Other)
        }
        fn visit_i64<E: de::Error>(self, _: i64) -> Result<Root, E> {
            Ok(Root::Other)
        }
        fn visit_u64<E: de::Error>(self, _: u64) -> Result<Root, E> {
            Ok(Root::Other)
        }
        fn visit_f64<E: de::Error>(self, _: f64) -> Result<Root, E> {
            Ok(Root::Other)
        }
        fn visit_str<E: de::Error>(self, _: &str) -> Result<Root, E> {
            Ok(Root::Other)
        }
        fn visit_unit<E: de::Error>(self) -> Result<Root, E> {
            Ok(Root::Other)
        }
        fn visit_none<E: de::Error>(self) -> Result<Root, E> {
            Ok(Root::Other)
        }
    }
}

/// `workdir` in lexical clean form: empty and `.` segments dropped, `..`
/// resolved against the segment before it; `""` for the checkout root.
pub fn clean_workdir(workdir: &str) -> String {
    if workdir.is_empty() {
        return String::new();
    }
    let absolute = workdir.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in workdir.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|p| *p != "..") => {
                parts.pop();
            }
            ".." if absolute => {}
            p => parts.push(p),
        }
    }
    let joined = parts.join("/");
    match (absolute, joined.as_str()) {
        (true, _) => format!("/{joined}"),
        (false, "") => String::new(),
        (false, _) => joined,
    }
}

/// Every way `new_text` breaks the rules for editing a started task: the steps
/// through `frozen_end` of `old_text` stay identical and in place, every
/// workflow-level field but `steps` stays unchanged, and no later slot reuses a
/// name in `used`. Both texts must already have passed [`check_submitted`].
pub fn frozen_edit_issues(
    old_text: &str,
    new_text: &str,
    new: &Workflow,
    frozen_end: usize,
    used: &std::collections::BTreeSet<String>,
) -> Vec<Issue> {
    let root = match crate::yaml::decode_all_repeated_keys::<Node>(new_text).map(|docs| docs.into_iter().next()) {
        Ok(Some(root)) => root,
        Ok(None) => return vec![syntax(crate::messages::DYN_EMPTY.to_owned(), 1)],
        Err(e) => return vec![syntax_error(&e.to_string())],
    };
    let decode = |text: &str| crate::yaml::decode_first::<WorkflowBody>(text).ok().flatten().unwrap_or_default();
    let (before, after) = (decode(old_text), decode(new_text));
    let mut out = frozen_step_issues(&before, &after, frozen_end);
    out.extend(frozen_field_issues(&before, &after));
    out.extend(reused_name_issues(new, frozen_end, used));
    finish(out, &root)
}

fn frozen_step_issues(before: &WorkflowBody, after: &WorkflowBody, frozen_end: usize) -> Vec<Issue> {
    let (old, new) = (before.steps.as_deref().unwrap_or_default(), after.steps.as_deref().unwrap_or_default());
    let mut out = Vec::new();
    for (i, entry) in old.iter().enumerate().take(frozen_end.saturating_add(1)) {
        let name = entry_name(entry);
        let found = match new.get(i) {
            None => "it was removed".to_owned(),
            Some(n) if entry_name(n) != name => format!("found step {} here", quote(entry_name(n))),
            Some(n) if n != entry => "it was changed".to_owned(),
            Some(_) => continue,
        };
        let mut issue = Issue::new(
            "frozen_step",
            &format!("steps[{i}]"),
            format!(
                "step {} at position {} is frozen (started, or inside the current loop) and must stay identical and in this position; {found}",
                quote(name),
                i.saturating_add(1)
            ),
        );
        issue.value = name.to_owned();
        out.push(issue);
    }
    out
}

fn entry_name(entry: &StepEntry) -> &str {
    match entry {
        StepEntry::Ref(name) => name,
        StepEntry::Inline(body) => body.name.as_deref().unwrap_or_default(),
    }
}

/// The workflow-level fields in this order; `input` compares
/// trimmed and `workdir` cleaned, and an absent text equals an empty one.
fn frozen_field_issues(a: &WorkflowBody, b: &WorkflowBody) -> Vec<Issue> {
    let text = |v: &Option<String>| v.clone().unwrap_or_default();
    let fields = [
        ("description", text(&a.description) != text(&b.description)),
        ("input", text(&a.input).trim() != text(&b.input).trim()),
        ("worktree", a.worktree != b.worktree),
        ("branch", text(&a.branch) != text(&b.branch)),
        ("checkout", text(&a.checkout) != text(&b.checkout)),
        ("target", text(&a.target) != text(&b.target)),
        ("workdir", clean_workdir(&text(&a.workdir)) != clean_workdir(&text(&b.workdir))),
        ("exclusive_workdir", a.exclusive_workdir.unwrap_or(false) != b.exclusive_workdir.unwrap_or(false)),
        ("agent", text(&a.agent) != text(&b.agent)),
        ("on_complete", text(&a.on_complete) != text(&b.on_complete)),
        ("summarizer_prompt", text(&a.summarizer_prompt) != text(&b.summarizer_prompt)),
        ("worktree-sync-paths", a.worktree_sync_paths != b.worktree_sync_paths),
        ("worktree-setup-command", text(&a.worktree_setup_command) != text(&b.worktree_setup_command)),
        (
            "worktree-setup-commands",
            a.worktree_setup_commands.clone().unwrap_or_default() != b.worktree_setup_commands.clone().unwrap_or_default(),
        ),
        ("tmux-setup-command", text(&a.tmux_setup_command) != text(&b.tmux_setup_command)),
        ("notifications", a.notifications != b.notifications),
        ("retry", a.retry != b.retry),
        ("idle_timeout", a.idle_timeout != b.idle_timeout),
    ];
    fields
        .into_iter()
        .filter(|(_, differs)| *differs)
        .map(|(key, _)| {
            Issue::new(
                "frozen_workflow_field",
                key,
                format!("workflow field {key} is frozen once the task has started"),
            )
        })
        .collect()
}

fn reused_name_issues(new: &Workflow, frozen_end: usize, used: &std::collections::BTreeSet<String>) -> Vec<Issue> {
    let mut out = Vec::new();
    for (i, step) in new.steps.iter().enumerate().skip(frozen_end.saturating_add(1)) {
        let position = i.saturating_add(1);
        for name in step.slot_names() {
            if !used.contains(&name) {
                continue;
            }
            let label = if name == step.name {
                format!("step {} at position {position}", quote(&name))
            } else {
                format!("{} in step {} at position {position}", quote(&name), quote(&step.name))
            };
            let mut issue = Issue::new(
                "step_name_reused",
                &format!("steps[{i}]"),
                format!("{label} reuses the name of a step that already ran in this task"),
            );
            issue.value = name;
            out.push(issue);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile(text: &str) -> Result<Workflow, Vec<Issue>> {
        compile_submitted(&Config::default(), text, "dynamic:1")
    }

    #[test]
    fn valid_definition_is_named_and_hidden() {
        let wf = compile("steps:\n  - {name: d1, prompt: go}\n").unwrap();
        assert_eq!(wf.name, "dynamic:1");
        assert!(wf.hidden);
        assert_eq!(wf.steps.len(), 1);
    }

    #[test]
    fn shape_errors() {
        let first = |text: &str| compile(text).unwrap_err()[0].message.clone();
        assert_eq!(first(""), "workflow document is empty");
        assert_eq!(first("# only\n"), "workflow document is empty");
        assert_eq!(first("- a\n"), "workflow document must be a mapping with a `steps:` list");
        assert_eq!(first("steps: []\n"), "a dynamic workflow must define at least one step under `steps:`");
        assert!(first("name: x\nsteps:\n  - {name: a}\n").starts_with("dynamic workflows must not set"));
        assert!(first("steps:\n  - a\n").starts_with("bare step reference \"a\""));
        assert_eq!(
            first("steps:\n  - {name: a}\n---\nsteps: []\n"),
            "expected a single YAML document, found more than one"
        );
    }

    #[test]
    fn named_checks_drop_the_name() {
        let issues = compile("on_complete: mege\nsteps:\n  - {name: a}\n").unwrap_err();
        assert_eq!(issues[0].kind, "on_complete");
        assert_eq!(
            issues[0].render(),
            "on_complete (line 1): on_complete: invalid value \"mege\" (must be \"commit\", \"merge\", or \"none\"); did you mean \"merge\"?"
        );
        assert!(invalid_message(&issues).starts_with("workflow_yaml is invalid (1 error(s)):\non_complete (line 1): "));
    }

    #[test]
    fn every_problem_located_and_sorted() {
        let text = "steps:\n  - name: a\n    agent: stb\n    prompt: x\n  - name: b\n    bogus: 1\n    prompt: y\n";
        let issues = compile(text).unwrap_err();
        let located: Vec<(&str, usize, &str)> = issues.iter().map(|i| (i.path.as_str(), i.line, i.kind)).collect();
        assert_eq!(located, [("steps[0].agent", 3, "unknown_agent"), ("steps[1].bogus", 6, "unknown_field")]);
        assert!(issues[1].valid_values.contains(&"prompt".to_owned()));
    }

    #[test]
    fn unknown_step_ref_warns() {
        let text = "steps:\n  - {name: plan, prompt: x}\n  - {name: b, prompt: '{{steps.pln.output}}'}\n";
        let checked = check_submitted(&Config::default(), text, "dynamic:1");
        assert!(checked.errors.is_empty(), "{:?}", checked.errors);
        let [w] = checked.warnings.as_slice() else { panic!("{:?}", checked.warnings) };
        assert_eq!((w.path.as_str(), w.line), ("steps[1].prompt", 3));
        assert!(w.message.ends_with("; did you mean \"plan\"?"), "{}", w.message);
    }

    #[test]
    fn old_step_output_names_are_rejected() {
        let text = "steps:\n  - {name: a, prompt: x, require_context: true}\n  - {name: b, prompt: x, loop: {goto: a, max_iterations: 1, exit_condition: {step_context_empty: a}}}\nnotifications: {notify_if: {step_context_nonempty: a}}\n";
        let issues = compile(text).unwrap_err();
        let unknown: Vec<&Issue> = issues.iter().filter(|i| i.kind == "unknown_field").collect();
        let paths: Vec<&str> = unknown.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "steps[0].require_context",
                "steps[1].loop.exit_condition.step_context_empty",
                "notifications.notify_if.step_context_nonempty"
            ],
            "{issues:?}"
        );
        assert!(unknown[2].valid_values.contains(&"step_output_nonempty".to_owned()), "{issues:?}");
    }

    #[test]
    fn new_step_output_names_are_accepted() {
        let text = "steps:\n  - {name: a, prompt: x, require_output: true}\n  - {name: b, prompt: x, loop: {goto: a, max_iterations: 1, exit_condition: {step_output_contains: a, marker: M}}}\nnotifications: {notify_if: {step_output_nonempty: a}}\n";
        assert!(compile(text).is_ok(), "{:?}", compile(text).err());
    }

    #[test]
    fn old_step_context_ref_warns() {
        let text = "steps:\n  - {name: plan, prompt: x}\n  - {name: b, prompt: '{{steps.plan.context}}'}\n";
        let checked = check_submitted(&Config::default(), text, "dynamic:1");
        let [w] = checked.warnings.as_slice() else { panic!("{:?}", checked.warnings) };
        assert!(w.message.contains("{{steps.plan.context}}"), "{}", w.message);
    }
}
