//! The commit message command's input and output.

/// The staged diff fed to the command is capped at this many bytes.
const MAX_DIFF_BYTES: usize = 128 << 10;

/// The stderr tail logged on a failure is capped at this many bytes.
pub(crate) const MAX_STDERR_LOG_BYTES: usize = 2 << 10;

/// Truncates `diff` to [`MAX_DIFF_BYTES`] at a line boundary and appends a
/// note saying so.
pub(crate) fn cap_diff(diff: &str) -> String {
    if diff.len() <= MAX_DIFF_BYTES {
        return diff.to_owned();
    }
    let mut cut = MAX_DIFF_BYTES;
    while !diff.is_char_boundary(cut) {
        cut = cut.saturating_sub(1);
    }
    let mut head = diff.get(..cut).unwrap_or_default();
    if let Some(i) = head.rfind('\n')
        && i > 0
    {
        head = head.get(..=i).unwrap_or(head);
    }
    format!(
        "{head}\n[diff truncated: first {} of {} bytes shown]\n",
        head.len(),
        diff.len()
    )
}

/// The first non-empty line, trimmed of whitespace.
pub(crate) fn first_line(text: &str) -> &str {
    text.split('\n').map(str::trim).find(|l| !l.is_empty()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_diff_is_unchanged() {
        assert_eq!(cap_diff("a\nb\n"), "a\nb\n");
    }

    #[test]
    fn large_diff_is_cut_at_a_line() {
        let line = "x".repeat(1000);
        let diff = format!("{line}\n").repeat(200);
        let capped = cap_diff(&diff);
        let shown = 130 * 1001;
        assert!(capped.ends_with(&format!("\n[diff truncated: first {shown} of {} bytes shown]\n", diff.len())));
        assert!(capped.starts_with(diff.get(..shown).unwrap()));
    }

    #[test]
    fn first_non_empty_line() {
        assert_eq!(first_line("\n  \n  feat: x  \nmore"), "feat: x");
        assert_eq!(first_line(" \n"), "");
    }
}
