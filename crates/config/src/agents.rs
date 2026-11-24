//! Agent records, their tier merge, variant, composed-reference and alias
//! expansion, and the checks ordinary loading applies.

use crate::file::AgentBody;
use crate::resolved::Config;
use crate::check::Located;
use domain::text::quote;
use std::collections::BTreeMap;

/// How an agent's steps run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentMode {
    Headless,
    Tmux,
}

/// A merged agent record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// The mode as written; empty means headless.
    pub mode: String,
    pub command: String,
    pub resume_command: String,
    pub chat_log_command: String,
    pub env: BTreeMap<String, String>,
    /// Declared variants as authored; empty on every record of the resolved
    /// registry.
    pub variants: BTreeMap<String, Agent>,
}

impl Agent {
    pub(crate) fn from_body(body: &AgentBody) -> Agent {
        Agent {
            mode: body.mode.clone().unwrap_or_default(),
            command: body.command.clone().unwrap_or_default(),
            resume_command: body.resume_command.clone().unwrap_or_default(),
            chat_log_command: body.chat_log_command.clone().unwrap_or_default(),
            env: body.env.clone().unwrap_or_default(),
            variants: body
                .variants
                .iter()
                .flatten()
                .map(|(name, v)| (name.clone(), Agent::from_body(v)))
                .collect(),
        }
    }

    /// The effective mode, or `None` for a value that is neither.
    pub fn effective_mode(&self) -> Option<AgentMode> {
        match self.mode.as_str() {
            "" | "headless" => Some(AgentMode::Headless),
            "tmux" => Some(AgentMode::Tmux),
            _ => None,
        }
    }
}

/// The fallback slug when nothing in the cascade names an agent.
pub const IMPLICIT_AGENT: &str = "claude";

/// The run-time error for a slug with no record.
pub fn no_agent_configured(slug: &str) -> String {
    format!(
        "no agent {} configured: define it under `agents:` in .sakusen.yml (or set `agent:`/`default_agent:` to an existing slug); run `sakusen init` in a fresh project to scaffold defaults",
        quote(slug)
    )
}

/// The slug rule: lowercase letters, digits and dashes, not starting with a
/// dash.
fn is_kebab(slug: &str) -> bool {
    slug.bytes().next().is_some_and(|b| b != b'-')
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Checks every authored record: slug, variant declarations and shape.
pub(crate) fn validate_records(agents: &BTreeMap<String, Agent>) -> Result<(), String> {
    for (slug, a) in agents {
        if !is_kebab(slug) {
            return Err(format!(
                "agents: invalid agent slug {} (must be kebab-case: [a-z0-9-]+)",
                quote(slug)
            ));
        }
        for (name, v) in &a.variants {
            if !is_kebab(name) {
                return Err(format!(
                    "agent {}: invalid variant name {} (must be kebab-case: [a-z0-9-]+)",
                    quote(slug),
                    quote(name)
                ));
            }
            if !v.variants.is_empty() {
                return Err(format!(
                    "agent {} variant {}: nested variants are not supported — declare each combination as its own variant of {}",
                    quote(slug),
                    quote(name),
                    quote(slug)
                ));
            }
        }
        validate_shape(slug, a)?;
    }
    Ok(())
}

/// One record's shape, authored or resolved.
fn validate_shape(slug: &str, a: &Agent) -> Result<(), String> {
    let Some(mode) = a.effective_mode() else {
        return Err(format!(
            "agent {}: invalid mode {} (must be \"headless\" or \"tmux\")",
            quote(slug),
            quote(&a.mode)
        ));
    };
    if a.command.trim().is_empty() {
        return Err(format!("agent {}: command is required", quote(slug)));
    }
    if !a.resume_command.is_empty() && a.resume_command.trim().is_empty() {
        return Err(format!("agent {}: resume_command must not be blank", quote(slug)));
    }
    if mode == AgentMode::Headless && !a.chat_log_command.is_empty() {
        return Err(format!(
            "agent {}: chat_log_command is only valid for tmux-mode agents",
            quote(slug)
        ));
    }
    Ok(())
}

/// Alias names follow the slug rule.
pub(crate) fn validate_alias_names(aliases: &BTreeMap<String, String>) -> Result<(), String> {
    match aliases.keys().find(|name| !is_kebab(name)) {
        Some(name) => Err(format!(
            "agent_aliases: invalid alias name {} (must be kebab-case: [a-z0-9-]+)",
            quote(name)
        )),
        None => Ok(()),
    }
}

/// A variant's effective record: a set field overrides, an empty one
/// inherits, and `env` merges per key.
fn resolve_variant(parent: &Agent, v: &Agent) -> Agent {
    let mut out = parent.clone();
    out.variants.clear();
    let set = |target: &mut String, value: &String| {
        if !value.is_empty() {
            target.clone_from(value);
        }
    };
    set(&mut out.mode, &v.mode);
    set(&mut out.command, &v.command);
    set(&mut out.resume_command, &v.resume_command);
    set(&mut out.chat_log_command, &v.chat_log_command);
    for (k, val) in &v.env {
        out.env.insert(k.clone(), val.clone());
    }
    out
}

/// Splits `parent[:modifier]*` into the parent and its sorted modifiers.
fn split_ref(reference: &str) -> Result<(&str, Vec<&str>), String> {
    let mut parts = reference.split(':');
    let parent = parts.next().unwrap_or_default();
    let mut mods: Vec<&str> = Vec::new();
    for m in parts {
        if mods.contains(&m) {
            return Err(format!(
                "agent ref {}: duplicate modifier {}",
                quote(reference),
                quote(m)
            ));
        }
        mods.push(m);
    }
    mods.sort_unstable();
    Ok((parent, mods))
}

fn join_ref(parent: &str, mods: &[&str]) -> String {
    std::iter::once(parent)
        .chain(mods.iter().copied())
        .collect::<Vec<_>>()
        .join(":")
}

/// The registry key of a reference: the parent, then its modifiers sorted.
pub(crate) fn canonical_ref(reference: &str) -> Option<String> {
    split_ref(reference).ok().map(|(p, mods)| join_ref(p, &mods))
}

/// Expands variants, composed references and aliases into the registry,
/// then checks every reference.
pub(crate) fn resolve_and_validate(cfg: &mut Config) -> Result<(), String> {
    validate_records(&cfg.agents)?;
    let declared = expand_variants(&mut cfg.agents)?;
    expand_composed_refs(cfg, &declared)?;
    resolve_aliases(cfg)?;
    validate_refs(cfg)
}

type Declared = BTreeMap<String, BTreeMap<String, Agent>>;

/// Inserts each variant as `<parent>:<variant>`.
fn expand_variants(agents: &mut BTreeMap<String, Agent>) -> Result<Declared, String> {
    let mut declared = Declared::new();
    let parents: Vec<String> = agents
        .iter()
        .filter(|(_, a)| !a.variants.is_empty())
        .map(|(slug, _)| slug.clone())
        .collect();
    for slug in parents {
        let Some(parent) = agents.get_mut(&slug) else { continue };
        let variants = std::mem::take(&mut parent.variants);
        let parent = parent.clone();
        for (name, v) in &variants {
            let key = format!("{slug}:{name}");
            let resolved = resolve_variant(&parent, v);
            validate_shape(&key, &resolved)?;
            agents.insert(key, resolved);
        }
        declared.insert(slug, variants);
    }
    Ok(declared)
}

/// Every reference in the configuration with the place it first appears,
/// sorted by reference.
fn collect_refs(cfg: &Config) -> BTreeMap<String, String> {
    let mut refs = BTreeMap::new();
    let mut add = |reference: &str, place: String| {
        if !reference.is_empty() {
            refs.entry(reference.to_owned()).or_insert(place);
        }
    };
    add(&cfg.default_agent, "default_agent".to_owned());
    for w in &cfg.workflows {
        add(&w.agent, format!("workflow {}", quote(&w.name)));
        for s in &w.steps {
            add(&s.agent, format!("workflow {} step {}", quote(&w.name), quote(&s.name)));
            for b in s.parallel.iter().flat_map(|p| &p.branches) {
                add(
                    &b.agent,
                    format!(
                        "workflow {} step {} branch {}",
                        quote(&w.name),
                        quote(&s.name),
                        quote(&b.name)
                    ),
                );
            }
        }
    }
    for (name, target) in &cfg.agent_aliases {
        add(target, format!("agent_aliases: alias {}", quote(name)));
    }
    refs
}

/// Materializes each composed reference that appears in the configuration.
fn expand_composed_refs(cfg: &mut Config, declared: &Declared) -> Result<(), String> {
    for (reference, place) in collect_refs(cfg) {
        let (parent, mods) = split_ref(&reference).map_err(|e| format!("{place}: {e}"))?;
        if mods.len() < 2 {
            continue;
        }
        let key = join_ref(parent, &mods);
        if cfg.agents.contains_key(&key) {
            continue;
        }
        let Some(parent_rec) = cfg.agents.get(parent) else { continue };
        let empty = BTreeMap::new();
        let variants = declared.get(parent).unwrap_or(&empty);
        let rec = compose(parent, &key, parent_rec, variants, &mods, &reference, &place)?;
        validate_shape(&key, &rec)?;
        cfg.agents.insert(key, rec);
    }
    Ok(())
}

/// Applies a reference's modifiers onto the parent; two modifiers setting
/// one field or env key to different values conflict.
fn compose(
    parent_slug: &str,
    canonical: &str,
    parent: &Agent,
    variants: &BTreeMap<String, Agent>,
    mods: &[&str],
    reference: &str,
    place: &str,
) -> Result<Agent, String> {
    let mut fields: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
    let mut env: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
    let mut out = parent.clone();
    out.variants.clear();
    for &m in mods {
        let Some(v) = variants.get(m) else {
            let names = if variants.is_empty() {
                "none".to_owned()
            } else {
                variants.keys().cloned().collect::<Vec<_>>().join(", ")
            };
            return Err(format!(
                "{place}: agent ref {}: unknown modifier {} for agent {} (declared variants: {names})",
                quote(reference),
                quote(m),
                quote(parent_slug)
            ));
        };
        let conflict = |prev: &str, what: &str| {
            format!(
                "{place}: agent ref {}: modifiers {} and {} both set {what} to different values",
                quote(canonical),
                quote(prev),
                quote(m)
            )
        };
        for (name, value) in [
            ("mode", &v.mode),
            ("command", &v.command),
            ("resume_command", &v.resume_command),
            ("chat_log_command", &v.chat_log_command),
        ] {
            if value.is_empty() {
                continue;
            }
            if let Some((prev, _)) = fields.get(name).filter(|(_, old)| *old != value.as_str()) {
                return Err(conflict(prev, name));
            }
            fields.insert(name, (m, value.as_str()));
        }
        for (k, value) in &v.env {
            if let Some((prev, _)) = env.get(k.as_str()).filter(|(_, old)| *old != value.as_str()) {
                return Err(conflict(prev, &format!("env {k}")));
            }
            env.insert(k.as_str(), (m, value.as_str()));
        }
        out = resolve_variant(&out, v);
    }
    Ok(out)
}

/// Inserts each alias as a copy of its target's record, checked against
/// the registry before any alias is inserted.
fn resolve_aliases(cfg: &mut Config) -> Result<(), String> {
    if cfg.agent_aliases.is_empty() {
        return Ok(());
    }
    validate_alias_names(&cfg.agent_aliases)?;
    let mut resolved = Vec::new();
    for (name, target) in &cfg.agent_aliases {
        if cfg.agents.contains_key(name) {
            return Err(format!(
                "agent_aliases: alias {} collides with an existing agent or variant slug",
                quote(name)
            ));
        }
        if cfg.agent_aliases.contains_key(target) {
            return Err(format!(
                "agent_aliases: alias {} targets alias {} — alias chains are not supported; point it directly at an agent or variant",
                quote(name),
                quote(target)
            ));
        }
        let Some(rec) = cfg.resolve_agent(target) else {
            return Err(format!(
                "agent_aliases: alias {} targets unknown agent {} (no such slug under `agents:`)",
                quote(name),
                quote(target)
            ));
        };
        resolved.push((name.clone(), rec.clone()));
    }
    cfg.agents.extend(resolved);
    Ok(())
}

fn unknown_agent(place: &str, slug: &str) -> String {
    format!(
        "{place}: unknown agent {} (no such slug under `agents:`)",
        quote(slug)
    )
}

/// Checks references against the merged registry.
fn validate_refs(cfg: &Config) -> Result<(), String> {
    let known = |slug: &str| slug.is_empty() || cfg.resolve_agent(slug).is_some();
    if !known(&cfg.default_agent) {
        return Err(unknown_agent("default_agent", &cfg.default_agent));
    }
    // System roles run synchronous passes: an explicit agent must resolve and
    // be headless.
    for (slug, place) in [
        (&cfg.merge_conflicts.agent, "merge_conflicts.agent"),
        (&cfg.summarizer.agent, "summarizer.agent"),
        (&cfg.summarizer.slug_agent, "summarizer.slug_agent"),
    ] {
        if slug.is_empty() {
            continue;
        }
        match cfg.resolve_agent(slug) {
            None => return Err(unknown_agent(place, slug)),
            Some(a) if a.effective_mode() == Some(AgentMode::Tmux) => {
                return Err(format!(
                    "{place} {}: must be a headless agent (tmux-mode agents cannot run synchronous passes)",
                    quote(slug)
                ));
            }
            Some(_) => {}
        }
    }
    validate_role_blocks(&cfg.merge_conflicts.timeout)?;
    check_workflow_refs(cfg)
}

/// The file-local rule of the role blocks: `merge_conflicts.timeout` parses.
/// The summarizer's exclusivity rules go with its removed `command` keys.
pub(crate) fn validate_role_blocks(timeout: &str) -> Result<(), String> {
    let trimmed = timeout.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    domain::duration::parse(trimmed)
        .map(|_| ())
        .map_err(|e| format!("merge_conflicts.timeout: invalid duration {}: {e}", quote(timeout)))
}

/// Workflow, step and branch references, and the headless rules of loop steps
/// and branches, and explicit advance on tmux steps only and fanout children.
fn check_workflow_refs(cfg: &Config) -> Result<(), String> {
    cfg.workflows.iter().try_for_each(|w| workflow_ref_issue(cfg, w))
}

/// [`check_workflow_refs`] for one workflow, which need not be in `cfg`.
pub(crate) fn workflow_ref_issue(cfg: &Config, w: &crate::workflow::Workflow) -> Result<(), String> {
    workflow_ref_issue_at(cfg, w).map_err(|issue| issue.message)
}

/// [`workflow_ref_issue`] with the problem's kind and path.
pub(crate) fn workflow_ref_issue_at(cfg: &Config, w: &crate::workflow::Workflow) -> Result<(), Located> {
    let default_agent = cfg.default_agent.as_str();
    let check = |slug: &str, place: &str, path: &str| {
        if slug.is_empty() || cfg.resolve_agent(slug).is_some() {
            Ok(())
        } else {
            Err(Located::new("unknown_agent", path, unknown_agent(place, slug)))
        }
    };
    let is_tmux = |reference: &str| {
        cfg.resolve_agent(reference)
            .is_some_and(|a| a.effective_mode() == Some(AgentMode::Tmux))
    };
    let place = format!("workflow {}", quote(&w.name));
    check(&w.agent, &place, "agent")?;
    for (i, s) in w.steps.iter().enumerate() {
        let path = format!("steps[{i}]");
        let step_place = format!("{place} step {}", quote(&s.name));
        check(&s.agent, &step_place, &format!("{path}.agent"))?;
        let step_ref = cascade(&[&s.agent, &w.agent, default_agent]);
        if s.loop_spec.is_some() && is_tmux(&step_ref) {
            return Err(Located::new(
                "agent",
                format!("{path}.loop"),
                format!("{step_place}: loop steps cannot use a tmux-mode agent"),
            ));
        }
        // Explicit advance only changes how sentinels are treated, so a
        // headless step would ignore it. Only enforceable when the reference
        // resolves.
        if s.advance == "explicit" && cfg.resolve_agent(&step_ref).is_some() && !is_tmux(&step_ref) {
            return Err(Located::new(
                "agent",
                format!("{path}.advance"),
                format!("{step_place}: advance: explicit requires a tmux-mode agent"),
            ));
        }
        // Fanout children run unattended; a missing child workflow is
        // reported elsewhere.
        if let Some(f) = &s.fanout {
            check_fanout_children(cfg, f, &step_place)
                .map_err(|m| Located::new("agent", format!("{path}.fanout"), m))?;
        }
        let declared = s.parallel.iter().flat_map(|p| p.branches.iter());
        for (j, (b, eff)) in declared.zip(s.effective_branches()).enumerate() {
            let branch_path = format!("{path}.parallel.branches[{j}].agent");
            let branch_place = format!("{step_place} branch {}", quote(&b.name));
            check(&b.agent, &branch_place, &branch_path)?;
            let slug = cascade(&[&eff.agent, &w.agent, default_agent]);
            if is_tmux(&slug) {
                return Err(Located::new(
                    "agent",
                    branch_path,
                    format!("{branch_place}: parallel branches cannot use a tmux-mode agent {}", quote(&slug)),
                ));
            }
        }
    }
    Ok(())
}

/// Why `reference`, which resolves to no agent, is a bad modifier stack: a
/// repeated modifier, or one its parent does not declare. `None` when the
/// parent itself is unknown or every modifier is declared.
pub(crate) fn modifier_issue(cfg: &Config, reference: &str) -> Option<String> {
    let (parent, mods) = match split_ref(reference) {
        Ok(split) => split,
        Err(e) => return Some(e),
    };
    if mods.is_empty() || !cfg.agents.contains_key(parent) {
        return None;
    }
    // Each declared variant is a registry entry `<parent>:<variant>`.
    let prefix = format!("{parent}:");
    let declared: Vec<&str> = cfg
        .agents
        .keys()
        .filter_map(|k| k.strip_prefix(&prefix))
        .filter(|v| !v.contains(':'))
        .collect();
    let unknown = mods.iter().find(|m| !declared.contains(m))?;
    let names = if declared.is_empty() { "none".to_owned() } else { declared.join(", ") };
    Some(format!(
        "agent ref {}: unknown modifier {} for agent {} (declared variants: {names})",
        quote(reference),
        quote(unknown),
        quote(parent)
    ))
}

/// A fanout's child workflows must run headless. The `nodes:` form checks each
/// node's effective workflow.
fn check_fanout_children(cfg: &Config, f: &crate::workflow::Fanout, place: &str) -> Result<(), String> {
    let targets: Vec<(String, String)> = if f.nodes.is_empty() {
        vec![("fanout".to_owned(), f.workflow.clone())]
    } else {
        f.nodes
            .iter()
            .map(|n| (format!("fanout node {}", quote(&n.name)), f.node_workflow(n)))
            .collect()
    };
    for (what, name) in targets {
        let Some(child) = cfg.workflows.iter().find(|w| w.name == name) else {
            continue;
        };
        if let Some(cs) = child.steps.iter().find(|cs| cfg.step_is_tmux(child, cs)) {
            return Err(format!(
                "{place}: {what} workflow {} step {} resolves to a tmux-mode agent (fanout children must run headless)",
                quote(&child.name),
                quote(&cs.name)
            ));
        }
    }
    Ok(())
}

/// The first non-empty reference, else the implicit agent.
fn cascade(refs: &[&str]) -> String {
    refs.iter()
        .find(|r| !r.is_empty())
        .copied()
        .unwrap_or(IMPLICIT_AGENT)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(mode: &str, env: &[(&str, &str)]) -> Agent {
        Agent {
            mode: mode.to_owned(),
            command: String::new(),
            resume_command: String::new(),
            chat_log_command: String::new(),
            env: env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(),
            variants: BTreeMap::new(),
        }
    }

    #[test]
    fn slug_rule() {
        assert!(is_kebab("bad-"));
        assert!(is_kebab("a1-2"));
        assert!(!is_kebab("-bad"));
        assert!(!is_kebab("x:y"));
        assert!(!is_kebab(""));
    }

    #[test]
    fn canonical_sorts_modifiers() {
        assert_eq!(canonical_ref("p:z:k").as_deref(), Some("p:k:z"));
        assert_eq!(canonical_ref("p").as_deref(), Some("p"));
        assert_eq!(canonical_ref("p:k:k"), None);
    }

    #[test]
    fn compose_conflicts() {
        let mut parent = agent("", &[("A", "0")]);
        parent.command = "run".to_owned();
        let variants: BTreeMap<String, Agent> = [
            ("x".to_owned(), agent("tmux", &[("A", "1")])),
            ("y".to_owned(), agent("", &[("A", "2")])),
            ("z".to_owned(), agent("headless", &[("B", "1")])),
        ]
        .into_iter()
        .collect();
        let got = compose("p", "p:x:y", &parent, &variants, &["x", "y"], "p:y:x", "here").unwrap_err();
        assert_eq!(got, r#"here: agent ref "p:x:y": modifiers "x" and "y" both set env A to different values"#);
        let got = compose("p", "p:x:z", &parent, &variants, &["x", "z"], "p:x:z", "here").unwrap_err();
        assert_eq!(got, r#"here: agent ref "p:x:z": modifiers "x" and "z" both set mode to different values"#);
        let ok = compose("p", "p:y:z", &parent, &variants, &["y", "z"], "p:y:z", "here").unwrap();
        assert_eq!(ok.env.get("A").map(String::as_str), Some("2"));
        assert_eq!(ok.env.get("B").map(String::as_str), Some("1"));
        assert_eq!(ok.command, "run");
    }
}
