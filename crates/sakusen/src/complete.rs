//! Shell completion: `completion <shell>` prints a
//! script, and the script asks the hidden `__complete` entry point for
//! candidates.
//!
//! `__complete <words...> <partial>` prints one candidate per line
//! (`<value>\t<description>`), then `:<directive>`. Directive 4 turns file
//! completion off; 0 leaves it to the shell.

use crate::cli::{Cli, CompletionShell};
use crate::{Ctx, CliError};
use clap::{Command, CommandFactory};
use domain::instance;
use domain::task::Status;
use std::io::Write;

/// The hidden entry point the scripts call.
pub const ENTRY: &str = "__complete";

/// File completion off.
const NO_FILE_COMP: u8 = 4;
/// The shell's default completion.
const DEFAULT: u8 = 0;

/// The task statuses a command's task-ID argument completes from; an empty
/// list offers every task. `None` for a command with no task completion.
fn task_statuses(command: &str) -> Option<&'static [Status]> {
    use Status::*;
    Some(match command {
        "start" => &[Pending],
        "stop" => &[Running],
        "retry" => &[Failed, MergeFailed],
        "retry-merge" => &[MergeFailed],
        "revert" => &[Completed],
        "continue" => &[AwaitingApproval, Tmux, Completed, Failed, MergeFailed],
        "cleanup" => &[Completed, Failed],
        "attach" => &[Running, Tmux],
        "tasks" | "edit" | "delete" | "logs" | "step-context" => &[],
        _ => return None,
    })
}

/// `sakusen __complete <words...> <partial>`.
pub fn complete(ctx: &Ctx, words: &[String], out: &mut dyn Write) -> Result<(), CliError> {
    let (partial, words) = match words.split_last() {
        Some((last, rest)) => (last.as_str(), rest),
        None => ("", words),
    };
    let mut root = Cli::command();
    root.build();
    let mut cmd = &root;
    let mut positionals = 0usize;
    for word in words {
        if word.starts_with('-') {
            continue;
        }
        if positionals == 0
            && let Some(sub) = cmd.find_subcommand(word)
        {
            cmd = sub;
            continue;
        }
        positionals += 1;
    }
    let directive = if partial.starts_with('-') {
        for arg in cmd.get_arguments().filter(|a| !a.is_hide_set()) {
            if let Some(long) = arg.get_long() {
                let flag = format!("--{long}");
                if flag.starts_with(partial) {
                    candidate(out, &flag, arg.get_help().map(ToString::to_string).as_deref())?;
                }
            }
        }
        NO_FILE_COMP
    } else if positionals == 0 && cmd.has_subcommands() {
        for sub in visible_subcommands(cmd) {
            if sub.get_name().starts_with(partial) {
                candidate(out, sub.get_name(), sub.get_about().map(ToString::to_string).as_deref())?;
            }
        }
        NO_FILE_COMP
    } else if let Some(statuses) = task_statuses(cmd.get_name()) {
        // Only the first positional completes.
        if positionals == 0 {
            for line in task_candidates(ctx, statuses) {
                writeln!(out, "{line}")?;
            }
        }
        NO_FILE_COMP
    } else {
        DEFAULT
    };
    writeln!(out, ":{directive}")?;
    Ok(())
}

fn visible_subcommands(cmd: &Command) -> impl Iterator<Item = &Command> {
    cmd.get_subcommands().filter(|s| !s.is_hide_set())
}

fn candidate(out: &mut dyn Write, value: &str, about: Option<&str>) -> std::io::Result<()> {
    match about {
        Some(about) if !about.is_empty() => writeln!(out, "{value}\t{about}"),
        _ => writeln!(out, "{value}"),
    }
}

/// Every task in the local database whose status is in `statuses` (all
/// when empty), as `<id>\t[<status>] <title>`. A database that cannot be
/// read offers nothing.
fn task_candidates(ctx: &Ctx, statuses: &[Status]) -> Vec<String> {
    let db = instance::db_path(&ctx.env);
    let read = async move {
        let (store, thread) = store::open(&db).await.ok()?;
        let tasks = store.list_tasks(store::TaskFilter::All).await.ok();
        drop(store);
        thread.join().await;
        tasks
    };
    let Ok(Some(tasks)) = crate::block_on(read) else {
        return Vec::new();
    };
    tasks
        .iter()
        .filter(|t| statuses.is_empty() || statuses.contains(&t.status))
        .map(|t| {
            let title = if t.title.is_empty() { crate::tasks_cmd::truncate(&t.input, 40) } else { t.title.clone() };
            format!("{}\t[{}] {title}", t.id, t.status)
        })
        .collect()
}

/// `sakusen completion <shell>`: the script for `shell`.
pub fn script(shell: &CompletionShell, out: &mut dyn Write) -> Result<(), CliError> {
    let bin = instance::binary_name();
    let ident = bin.replace('-', "_");
    let text = match shell {
        CompletionShell::Bash => BASH,
        CompletionShell::Zsh => ZSH,
        CompletionShell::Fish => FISH,
        CompletionShell::Powershell => POWERSHELL,
    };
    write!(out, "{}", text.replace("@BIN@", bin).replace("@IDENT@", &ident).replace("@ENTRY@", ENTRY))?;
    Ok(())
}

const BASH: &str = r#"# bash completion for @BIN@
# Load it with: source <(@BIN@ completion bash)
__@IDENT@_complete() {
    local cur out directive
    cur="${COMP_WORDS[COMP_CWORD]}"
    out=$("${COMP_WORDS[0]}" @ENTRY@ "${COMP_WORDS[@]:1:COMP_CWORD-1}" "$cur" 2>/dev/null) || return
    directive=${out##*:}
    out=${out%:*}
    COMPREPLY=()
    local line
    while IFS='' read -r line; do
        [ -n "$line" ] && COMPREPLY+=("${line%%$'\t'*}")
    done <<< "$out"
    if [ ${#COMPREPLY[@]} -eq 0 ] && [ $((directive & 4)) -eq 0 ]; then
        compopt -o default 2>/dev/null
    fi
}
complete -F __@IDENT@_complete @BIN@
"#;

const ZSH: &str = r#"#compdef @BIN@
# zsh completion for @BIN@
# Load it with: source <(@BIN@ completion zsh)
_@IDENT@() {
    local -a lines candidates
    local out directive line
    out=$("${words[1]}" @ENTRY@ "${(@)words[2,CURRENT-1]}" "${words[CURRENT]}" 2>/dev/null) || return
    lines=("${(@f)out}")
    directive=${lines[-1]#:}
    for line in "${(@)lines[1,-2]}"; do
        [[ -n $line ]] && candidates+=("${line/$'\t'/:}")
    done
    if (( ${#candidates} )); then
        _describe 'values' candidates
    elif (( (directive & 4) == 0 )); then
        _files
    fi
}
compdef _@IDENT@ @BIN@
"#;

const FISH: &str = r#"# fish completion for @BIN@
# Load it with: @BIN@ completion fish | source
function __@IDENT@_complete
    set -l words (commandline -opc)
    set -l cur (commandline -ct)
    set -l out ($words[1] @ENTRY@ $words[2..-1] "$cur" 2>/dev/null)
    or return
    for line in $out[1..-2]
        test -n "$line"; and echo $line
    end
end
complete -c @BIN@ -f -a '(__@IDENT@_complete)'
"#;

const POWERSHELL: &str = r#"# powershell completion for @BIN@
# Load it with: @BIN@ completion powershell | Out-String | Invoke-Expression
Register-ArgumentCompleter -CommandName '@BIN@' -Native -ScriptBlock {
    param($WordToComplete, $CommandAst, $CursorPosition)
    $words = @($CommandAst.CommandElements | Select-Object -Skip 1 | ForEach-Object { $_.ToString() })
    if ($WordToComplete -ne '' -and $words.Count -gt 0) { $words = $words[0..($words.Count - 2)] }
    $out = & '@BIN@' @ENTRY@ @words "$WordToComplete" 2>$null
    $out | Where-Object { $_ -and -not $_.StartsWith(':') } | ForEach-Object {
        $parts = $_ -split "`t", 2
        $desc = if ($parts.Count -gt 1 -and $parts[1]) { $parts[1] } else { $parts[0] }
        [System.Management.Automation.CompletionResult]::new($parts[0], $parts[0], 'ParameterValue', $desc)
    }
}
"#;
