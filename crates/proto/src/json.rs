//! The only encoders for held JSON output, so every held JSON document
//! shares one layout and one string escaping.

use serde::Serialize;
use serde_json::ser::{CompactFormatter, Formatter, PrettyFormatter};
use std::io::{self, Write};

/// Wraps a serde formatter and escapes `<`, `>`, `&`, U+2028 and U+2029 as
/// `\u003c`, `\u003e`, `\u0026`, `\u2028` and `\u2029`. serde_json already
/// writes `\b`, `\f` and lowercase `\u00XX` for other control characters.
struct JsonEscape<F>(F);

fn write_escaped_fragment<W: ?Sized + Write>(w: &mut W, fragment: &str) -> io::Result<()> {
    let mut start = 0;
    for (i, c) in fragment.char_indices() {
        let escape = match c {
            '<' => "\\u003c",
            '>' => "\\u003e",
            '&' => "\\u0026",
            '\u{2028}' => "\\u2028",
            '\u{2029}' => "\\u2029",
            _ => continue,
        };
        w.write_all(fragment.get(start..i).unwrap_or_default().as_bytes())?;
        w.write_all(escape.as_bytes())?;
        start = i + c.len_utf8();
    }
    w.write_all(fragment.get(start..).unwrap_or_default().as_bytes())
}

macro_rules! delegate {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {
        $(fn $name<W: ?Sized + Write>(&mut self, w: &mut W $(, $arg: $ty)*) -> io::Result<()> {
            self.0.$name(w $(, $arg)*)
        })*
    };
}

impl<F: Formatter> Formatter for JsonEscape<F> {
    fn write_string_fragment<W: ?Sized + Write>(&mut self, w: &mut W, fragment: &str) -> io::Result<()> {
        write_escaped_fragment(w, fragment)
    }

    delegate! {
        begin_array();
        end_array();
        begin_array_value(first: bool);
        end_array_value();
        begin_object();
        end_object();
        begin_object_key(first: bool);
        end_object_key();
        begin_object_value();
        end_object_value();
    }
}

fn encode<T: Serialize + ?Sized, F: Formatter>(v: &T, formatter: F) -> Result<Vec<u8>, serde_json::Error> {
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, JsonEscape(formatter));
    v.serialize(&mut ser)?;
    Ok(out)
}

/// Two-space pretty JSON with a trailing newline (CLI `--json`).
pub fn cli_json<T: Serialize + ?Sized>(w: &mut dyn Write, v: &T) -> io::Result<()> {
    let mut bytes = encode(v, PrettyFormatter::with_indent(b"  ")).map_err(io::Error::other)?;
    bytes.push(b'\n');
    w.write_all(&bytes)
}

/// Two-space pretty JSON with no trailing newline (MCP tool results).
pub fn mcp_json<T: Serialize + ?Sized>(v: &T) -> Result<String, serde_json::Error> {
    let bytes = encode(v, PrettyFormatter::with_indent(b"  "))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Compact JSON with a trailing newline.
pub fn compact_line<T: Serialize + ?Sized>(w: &mut dyn Write, v: &T) -> io::Result<()> {
    let mut bytes = encode(v, CompactFormatter).map_err(io::Error::other)?;
    bytes.push(b'\n');
    w.write_all(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn escapes_html_and_line_separators() {
        let mut out = Vec::new();
        compact_line(&mut out, &json!({"s": "<a&b>\u{2028}\u{8}\u{c}\u{1}\"\\\n"})).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\"s\":\"\\u003ca\\u0026b\\u003e\\u2028\\b\\f\\u0001\\\"\\\\\\n\"}\n"
        );
    }

    #[test]
    fn pretty_layout() {
        let mut out = Vec::new();
        cli_json(&mut out, &json!({"a": [1, 2], "b": [], "c": {}})).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": [],\n  \"c\": {}\n}\n"
        );
        assert_eq!(mcp_json(&json!([])).unwrap(), "[]");
    }
}
