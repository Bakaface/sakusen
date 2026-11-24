//! Generated titles and slugs. Calls go through the summarizer agent's file contract.

use config::Config;
use domain::task::{sanitize_title, slugify};
use exec::sync::AgentCall;
use std::path::Path;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// The one deadline the title and slug calls share.
pub const REFINE_TIMEOUT: Duration = Duration::from_secs(30);

/// Bytes of input the no-summarizer fallback title keeps.
const FALLBACK_TITLE_BYTES: usize = 80;

const TITLE_PROMPT: &str = "Generate a concise task title (one short sentence, max 80 characters, no quotes, no prefix like 'Title:') for the task in <task-input>. Base the title solely on that text — ignore any project instructions or codebase context you may have been given.\n\n<task-input>\n{{input}}\n</task-input>";

const SLUG_PROMPT: &str = "Name the task in <task-input> in 2-4 lowercase words joined by dashes (letters and digits only). Base the name solely on the text inside <task-input> — ignore any project instructions or codebase context you may have been given. The name must describe what the task is about, and must never contain format or meta words such as \"kebab\", \"slug\", \"case\", \"task\" or \"name\". Answer with the name alone: no quotes, no prose, no prefix like 'Slug:'.\n\n<task-input>\n{{input}}\n</task-input>";

/// What refinement starts from.
#[derive(Debug, Clone)]
pub struct Request {
    pub task_id: i64,
    /// The task's resolved input.
    pub input: String,
    /// The title the task was created with.
    pub provisional_title: String,
    /// The caller gave a title, so no title call runs.
    pub title_given: bool,
    /// The caller's slug as given; non-blank skips the slug call.
    pub slug: String,
}

/// Decides the final title and slug. A failed call is logged; the title then
/// stays provisional and the slug comes from the title. Refinement itself
/// never fails.
pub async fn refine(
    cfg: Option<&Config>,
    project_dir: &Path,
    req: &Request,
    cancel: &CancellationToken,
    log: &crate::DaemonLog,
) -> (String, String) {
    let input = req.input.trim();
    let title_runner = cfg.and_then(title_agent);
    let slug_runner = cfg.and_then(slug_agent);
    let want_title = !input.is_empty() && title_runner.is_some() && !req.title_given;
    let want_slug = !input.is_empty() && slug_runner.is_some() && req.slug.trim().is_empty();

    let mut title = req.provisional_title.clone();
    if !req.title_given && !input.is_empty() && title_runner.is_none() {
        let fallback = sanitize_title(&truncate_title_input(input));
        if !fallback.is_empty() {
            title = fallback;
        }
    }

    let deadline = cancel.child_token();
    let title_call = async {
        match (want_title, cfg, title_runner) {
            (true, Some(cfg), Some(agent)) => {
                let prompt = render_prompt(&cfg.summarizer.title_prompt, TITLE_PROMPT, input);
                Some(
                    call(agent, "title", &prompt, project_dir, &deadline)
                        .await
                        .and_then(|out| {
                            let t = sanitize_title(&out);
                            if t.is_empty() {
                                Err("summarizer returned empty title".to_owned())
                            } else {
                                Ok(t)
                            }
                        }),
                )
            }
            _ => None,
        }
    };
    let slug_call = async {
        match (want_slug, cfg, slug_runner) {
            (true, Some(cfg), Some(agent)) => {
                let prompt = render_prompt(&cfg.summarizer.slug_prompt, SLUG_PROMPT, input);
                Some(
                    call(agent, "slug", &prompt, project_dir, &deadline)
                        .await
                        .and_then(|out| {
                            let s = out.trim().to_owned();
                            if s.is_empty() {
                                Err("summarizer returned empty slug".to_owned())
                            } else if !is_slug_token(&s) {
                                Err(format!("summarizer returned a non-slug answer: {s:?}"))
                            } else {
                                Ok(s)
                            }
                        }),
                )
            }
            _ => None,
        }
    };
    let (generated_title, generated_slug) = tokio::join!(title_call, slug_call);
    match generated_title {
        Some(Ok(t)) => title = t,
        Some(Err(e)) => log(&format!(
            "Failed to generate AI title for task #{}: title generation failed: {e}",
            req.task_id
        )),
        None => {}
    }
    let mut slug = slugify(&req.slug);
    if slug.is_empty() {
        match generated_slug {
            Some(Ok(s)) => slug = s,
            Some(Err(e)) => log(&format!(
                "Failed to generate AI slug for task #{}: slug generation failed: {e}",
                req.task_id
            )),
            None => {}
        }
    }
    if slug.is_empty() {
        slug = slugify(&title);
    }
    (title, slug)
}

/// Runs one summarizer call in the project root under the shared deadline.
async fn call(
    agent: &config::Agent,
    purpose: &str,
    prompt: &str,
    project_dir: &Path,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let call = AgentCall {
        command: agent.command.clone(),
        env: agent.env.clone(),
        purpose: purpose.to_owned(),
        project_path: project_dir.to_string_lossy().into_owned(),
        cwd: (!project_dir.as_os_str().is_empty()).then(|| project_dir.to_path_buf()),
    };
    exec::sync::run_agent(call, prompt, REFINE_TIMEOUT, cancel).await
}

/// The record title calls run, when the summarizer is configured.
fn title_agent(cfg: &Config) -> Option<&config::Agent> {
    let reference = cfg.summarizer.agent.trim();
    if reference.is_empty() {
        return None;
    }
    cfg.resolve_agent(reference)
}

/// The record slug calls run: `slug_agent`, else the shared `agent`.
fn slug_agent(cfg: &Config) -> Option<&config::Agent> {
    let own = cfg.summarizer.slug_agent.trim();
    if own.is_empty() {
        return title_agent(cfg);
    }
    cfg.resolve_agent(own)
}

/// An override when non-blank, else the built-in; `{{input}}` is replaced, and a prompt without it
/// gets the input appended.
fn render_prompt(custom: &str, builtin: &str, input: &str) -> String {
    let template = match custom.trim() {
        "" => builtin,
        t => t,
    };
    if template.contains("{{input}}") {
        template.replace("{{input}}", input)
    } else {
        format!("{template}\n\n{input}")
    }
}

/// One token of letters, digits, `.`, `_` or `-`, opening and closing on a letter or digit, without
/// `..`.
fn is_slug_token(s: &str) -> bool {
    let edge = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    edge(s.chars().next())
        && edge(s.chars().last())
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && !s.contains("..")
}

/// The input's first line, trimmed and cut to 80 bytes on a character boundary.
fn truncate_title_input(input: &str) -> String {
    let line = input.trim().split('\n').next().unwrap_or_default().trim();
    if line.len() <= FALLBACK_TITLE_BYTES {
        return line.to_owned();
    }
    let mut end = FALLBACK_TITLE_BYTES;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    line.get(..end).unwrap_or(line).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts() {
        assert_eq!(render_prompt("", "a {{input}} b", "x"), "a x b");
        assert_eq!(render_prompt("  ", "a {{input}}", "x"), "a x");
        assert_eq!(render_prompt("Name it", "unused", "x"), "Name it\n\nx");
        assert!(TITLE_PROMPT.ends_with("<task-input>\n{{input}}\n</task-input>"));
    }

    #[test]
    fn slug_tokens() {
        assert!(is_slug_token("generated-slug"));
        assert!(is_slug_token("v1.2_x"));
        assert!(is_slug_token("ü"));
        assert!(!is_slug_token("-a"));
        assert!(!is_slug_token("a b"));
        assert!(!is_slug_token("a..b"));
        assert!(!is_slug_token(""));
    }

    #[test]
    fn fallback_title_cut_on_a_char_boundary() {
        let long = format!("{}é tail", "a".repeat(79));
        assert_eq!(truncate_title_input(&long), "a".repeat(79));
        assert_eq!(truncate_title_input("  first \nsecond"), "first");
    }
}
