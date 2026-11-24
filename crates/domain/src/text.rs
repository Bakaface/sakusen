//! Text formatting shared by held messages.

use std::fmt::Write;

/// A string double-quoted, with `"` and `\`
/// escaped, the C escapes `\a \b \f \n \r \t \v`, other C0 controls and DEL as
/// `\xNN`, and C1 controls as `\u00NN`.
///
/// Other non-printable characters are kept verbatim, because no held
/// message quotes one.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{b}' => out.push_str("\\v"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c if (0x80..0xa0).contains(&(c as u32)) => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The text for an OS error: the C
/// library's message with a lowercase first letter and no `(os error N)`
/// suffix, as in `no such file or directory`. Other errors keep Rust's text.
pub fn os_error(err: &std::io::Error) -> String {
    let text = err.to_string();
    let Some(code) = err.raw_os_error() else {
        return text;
    };
    let suffix = format!(" (os error {code})");
    let message = text.strip_suffix(&suffix).unwrap_or(&text);
    let mut chars = message.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{os_error, quote};

    #[test]
    fn os_errors_read_lowercase() {
        let err = std::io::Error::from_raw_os_error(2);
        assert_eq!(os_error(&err), "no such file or directory");
        let other = std::io::Error::other("custom Text");
        assert_eq!(os_error(&other), "custom Text");
    }

    #[test]
    fn quotes_with_escapes() {
        assert_eq!(quote("bogus"), r#""bogus""#);
        assert_eq!(quote(""), r#""""#);
        assert_eq!(quote("a\"b\\c"), r#""a\"b\\c""#);
        assert_eq!(quote("x\ny\t\u{1}\u{7f}"), r#""x\ny\t\x01\x7f""#);
        assert_eq!(quote("\u{85}é"), "\"\\u0085é\"");
    }
}
