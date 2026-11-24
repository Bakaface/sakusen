//! The text for argument and flag errors:
//! `Error: <message>` once, then the command's usage.

use crate::cli::Cli;
use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Command, CommandFactory};

/// The text to print for a usage error clap reported, or `None` when the
/// error is not one this renderer knows; `args` are the process arguments
/// after the program name.
pub fn render(e: &clap::Error, args: &[String]) -> Option<String> {
    let mut root = Cli::command();
    // Building sets each subcommand's full display name and its arguments'
    // value counts.
    root.build();
    let found = walk(&root, args);
    let message = match e.kind() {
        ErrorKind::UnknownArgument => {
            let token = invalid_arg(e)?;
            if let Some(long) = token.strip_prefix("--") {
                let name = long.split('=').next().unwrap_or_default();
                format!("unknown flag: --{name}")
            } else if let Some(short) = token.strip_prefix('-')
                && let Some(c) = short.chars().next()
            {
                format!("unknown shorthand flag: '{c}' in {token}")
            } else {
                count_message(&found)
            }
        }
        ErrorKind::MissingRequiredArgument
        | ErrorKind::TooFewValues
        | ErrorKind::TooManyValues
        | ErrorKind::WrongNumberOfValues => {
            // A missing required flag is not a positional count error.
            if invalid_args(e).iter().any(|a| a.starts_with('-')) {
                return None;
            }
            count_message(&found)
        }
        ErrorKind::ValueValidation | ErrorKind::InvalidValue => {
            let value = match e.get(ContextKind::InvalidValue) {
                Some(ContextValue::String(v)) => v.clone(),
                _ => return None,
            };
            let arg = invalid_arg(e)?;
            let flag = arg.split_whitespace().next().unwrap_or_default().to_owned();
            if !flag.starts_with('-') {
                return None;
            }
            let source = std::error::Error::source(e);
            if value.is_empty() && source.is_none() {
                // A flag given last with no value.
                let short = found
                    .cmd
                    .get_arguments()
                    .find(|a| a.get_long().is_some_and(|l| flag == format!("--{l}")))
                    .and_then(clap::Arg::get_short);
                let message = match short {
                    Some(c) if args.iter().rev().any(|a| *a == format!("-{c}")) => {
                        format!("flag needs an argument: '{c}' in -{c}")
                    }
                    _ => format!("flag needs an argument: {flag}"),
                };
                let usage = found.cmd.clone().render_usage().to_string();
                return Some(format!("Error: {message}\n\n{}\n", usage.trim_end()));
            }
            let cause = std::error::Error::source(e).map(ToString::to_string).unwrap_or_else(|| "invalid value".to_owned());
            format!(
                "invalid argument {} for {} flag: {cause}",
                domain::text::quote(&value),
                domain::text::quote(&flag)
            )
        }
        _ => return None,
    };
    let usage = found.cmd.clone().render_usage().to_string();
    Some(format!("Error: {message}\n\n{}\n", usage.trim_end()))
}

/// The command the arguments reach and what they hold for it.
struct Found<'a> {
    cmd: &'a Command,
    /// The command path, such as `sakusen projects list`.
    path: String,
    /// The positional arguments given to `cmd`.
    positionals: Vec<String>,
}

/// Follows the arguments down the subcommand tree, skipping flags and their
/// values, and collects the positional arguments of the command reached.
fn walk<'a>(root: &'a Command, args: &[String]) -> Found<'a> {
    let mut cmd = root;
    let mut path = vec![root.get_name().to_owned()];
    let mut positionals = Vec::new();
    let mut rest = args.iter();
    while let Some(token) = rest.next() {
        if token == "--" {
            positionals.extend(rest.by_ref().cloned());
            break;
        }
        if let Some(long) = token.strip_prefix("--") {
            if !long.contains('=') && takes_value(cmd, |a| a.get_long() == Some(long)) {
                rest.next();
            }
            continue;
        }
        if let Some(short) = token.strip_prefix('-')
            && !short.is_empty()
        {
            let mut chars = short.chars();
            if let Some(c) = chars.next()
                && chars.next().is_none()
                && takes_value(cmd, |a| a.get_short() == Some(c))
            {
                rest.next();
            }
            continue;
        }
        if positionals.is_empty()
            && let Some(sub) = cmd.find_subcommand(token)
        {
            path.push(sub.get_name().to_owned());
            cmd = sub;
            continue;
        }
        positionals.push(token.clone());
    }
    Found { cmd, path: path.join(" "), positionals }
}

/// Whether the flag of `cmd` matching `is` takes a value.
fn takes_value(cmd: &Command, is: impl Fn(&clap::Arg) -> bool) -> bool {
    cmd.get_arguments()
        .find(|a| !a.is_positional() && is(a))
        .is_some_and(|a| a.get_action().takes_values())
}

/// The positional-count message for the command reached.
fn count_message(found: &Found<'_>) -> String {
    let (mut min, mut max) = (0usize, 0usize);
    for arg in found.cmd.get_positionals().filter(|a| !a.is_hide_set()) {
        let range = arg.get_num_args().unwrap_or_default();
        if arg.is_required_set() {
            min += range.min_values();
        }
        max = max.saturating_add(range.max_values());
    }
    let n = found.positionals.len();
    match (min, max) {
        (_, 0) => format!(
            "unknown command {} for {}",
            domain::text::quote(found.positionals.first().map(String::as_str).unwrap_or_default()),
            domain::text::quote(&found.path)
        ),
        (min, max) if min == max => format!("accepts {max} arg(s), received {n}"),
        (_, usize::MAX) => format!("requires at least {min} arg(s), only received {n}"),
        (0, max) => format!("accepts at most {max} arg(s), received {n}"),
        (min, max) => format!("accepts between {min} and {max} arg(s), received {n}"),
    }
}

/// The argument an error names, as clap rendered it.
fn invalid_arg(e: &clap::Error) -> Option<String> {
    invalid_args(e).into_iter().next()
}

fn invalid_args(e: &clap::Error) -> Vec<String> {
    match e.get(ContextKind::InvalidArg) {
        Some(ContextValue::String(s)) => vec![s.clone()],
        Some(ContextValue::Strings(s)) => s.clone(),
        _ => Vec::new(),
    }
}
