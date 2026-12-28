//! Scalars as source text: where a value sits after its key, how far a block
//! scalar reaches, and the ways to write a string.

/// `src[from..to]`, empty when out of range.
pub(super) fn cut(src: &str, from: usize, to: usize) -> &str {
    src.get(from..to).unwrap_or_default()
}

pub(super) fn line_start(src: &str, pos: usize) -> usize {
    cut(src, 0, pos).rfind('\n').map_or(0, |i| i + 1)
}

/// The start of the line after `pos`, or the end of the text.
pub(super) fn next_line(src: &str, pos: usize) -> usize {
    cut(src, pos, src.len()).find('\n').map_or(src.len(), |i| pos + i + 1)
}

/// The column of `pos`, not counting a byte order mark.
pub(super) fn column(src: &str, pos: usize) -> usize {
    cut(src, line_start(src, pos), pos).chars().filter(|c| *c != '\u{feff}').count()
}

/// The file's line ending.
pub(super) fn eol(src: &str) -> &'static str {
    match src.find('\n') {
        Some(i) if cut(src, 0, i).ends_with('\r') => "\r\n",
        _ => "\n",
    }
}

pub(super) fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// Whether `rest`, the end of a line, holds nothing or a comment.
pub(super) fn ends_line(rest: &str) -> bool {
    let trimmed = rest.trim_start();
    trimmed.is_empty() || (trimmed.starts_with('#') && trimmed.len() < rest.len())
}

/// How many blank lines follow `pos`, a line start.
pub(super) fn blanks_after(src: &str, pos: usize) -> usize {
    cut(src, pos, src.len()).split_inclusive('\n').take_while(|l| l.ends_with('\n') && l.trim().is_empty()).count()
}

/// The first character of the value after the key ending at `key_end`, past
/// its tag and anchor; the position right after the colon when there is none.
/// `None` when no colon follows the key on its line.
pub(super) fn value_start(src: &str, key_end: usize) -> Option<usize> {
    let rest = src.get(key_end..)?;
    let gap = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    let colon = key_end + gap;
    src.get(colon..)?.starts_with(':').then_some(())?;
    let mut at = colon + 1;
    loop {
        let rest = src.get(at..)?;
        let trimmed = rest.trim_start();
        let start = at + rest.len() - trimmed.len();
        match trimmed.chars().next() {
            None => return Some(colon + 1),
            Some('#') => at = next_line(src, start),
            Some('!' | '&') => at = start + trimmed.find(char::is_whitespace).unwrap_or(trimmed.len()),
            Some(_) => return Some(start),
        }
    }
}

/// The end of the flow collection whose bracket is at `start`.
pub(super) fn flow_end(src: &str, start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    // The last character that is not blank, which tells an opening quote from
    // an apostrophe, and the one right before.
    let (mut solid, mut prev) = (' ', ' ');
    let mut comment = false;
    let mut chars = src.get(start..)?.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match quote {
            Some('"') if c == '\\' => drop(chars.next()),
            Some('\'') if c == '\'' && chars.peek().is_some_and(|(_, n)| *n == '\'') => drop(chars.next()),
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None if comment => comment = c != '\n',
            None => match c {
                '#' if prev.is_whitespace() => comment = true,
                '"' | '\'' if matches!(solid, '[' | '{' | ',' | ':' | '?') => quote = Some(c),
                '[' | '{' => depth += 1,
                ']' | '}' => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(start + i + 1);
                    }
                }
                _ => {}
            },
        }
        prev = c;
        if !c.is_whitespace() && !comment {
            solid = c;
        }
    }
    None
}

/// A block scalar in the source.
#[derive(Debug, Clone, Copy)]
pub(super) struct Block<'a> {
    pub(super) folded: bool,
    /// The indicators after `|` or `>`.
    pub(super) indicators: &'a str,
    /// The end of the header's indicators and of its whole line.
    pub(super) header_end: usize,
    pub(super) body: usize,
    /// The end of the content; blank lines after it count only under `+`.
    pub(super) end: usize,
    /// The content's indentation; `None` without content.
    pub(super) indent: Option<usize>,
}

/// The block scalar whose header starts at `at`, under a parent indented by
/// `parent`.
pub(super) fn block_at(src: &str, at: usize, parent: usize) -> Option<Block<'_>> {
    let rest = src.get(at..)?;
    let folded = match rest.chars().next()? {
        '|' => false,
        '>' => true,
        _ => return None,
    };
    let after = rest.get(1..)?;
    let len = after.find(|c: char| !matches!(c, '+' | '-' | '1'..='9')).unwrap_or(after.len());
    let indicators = after.get(..len)?;
    let header_end = at + 1 + len;
    let body = next_line(src, header_end);
    let digit = indicators.chars().find_map(|c| c.to_digit(10)).and_then(|d| usize::try_from(d).ok());
    let mut indent = digit.map(|d| parent + d);
    let (mut pos, mut end, mut filled) = (body, body, false);
    for line in cut(src, body, src.len()).split_inclusive('\n') {
        pos += line.len();
        let text = line.trim_end_matches(['\n', '\r']);
        let spaces = indent_of(text);
        if spaces == text.len() && indent.is_none_or(|i| spaces <= i) {
            if indicators.contains('+') {
                end = pos;
            }
            continue;
        }
        if spaces < indent.unwrap_or(parent + 1) {
            break;
        }
        indent = Some(indent.unwrap_or(spaces));
        filled = true;
        end = pos;
    }
    Some(Block { folded, indicators, header_end, body, end, indent: indent.filter(|_| filled) })
}

/// The block scalar whose content starts at `start`, found from the header on
/// the last line before it that is not blank.
pub(super) fn block_around(src: &str, start: usize) -> Option<Block<'_>> {
    let mut line_at = line_start(src, start);
    if !cut(src, line_at, start).trim().is_empty() {
        return None;
    }
    loop {
        let prev = line_start(src, line_at.checked_sub(1)?);
        let line = cut(src, prev, line_at);
        line_at = prev;
        if line.trim().is_empty() {
            continue;
        }
        let code = line.split(" #").next().unwrap_or_default();
        let word = code.split_whitespace().last()?;
        let header = prev + code.rfind(word)?;
        let parent = cut(src, prev, header).rfind("- ")?;
        return block_at(src, header, parent);
    }
}

/// How to write a block scalar.
#[derive(Debug, Clone, Copy)]
pub(super) struct Style {
    pub(super) folded: bool,
    pub(super) indent: usize,
    /// The indentation indicator.
    pub(super) digit: Option<usize>,
}

/// The chomping indicator that keeps `text`'s trailing newlines.
fn chomp_of(text: &str) -> &'static str {
    match trailing_newlines(text) {
        0 => "-",
        1 => "",
        _ => "+",
    }
}

fn trailing_newlines(text: &str) -> usize {
    text.len() - text.trim_end_matches('\n').len()
}

/// Whether `text` needs a `+` header.
pub(super) fn keeps(text: &str) -> bool {
    trailing_newlines(text) > 1
}

/// The header writing `text` in `style`.
pub(super) fn header(text: &str, style: Style) -> String {
    let digit = style.digit.map(|d| d.to_string()).unwrap_or_default();
    format!("{}{digit}{}", if style.folded { '>' } else { '|' }, chomp_of(text))
}

/// The lines of `text` as block scalar content. A header that keeps (`+`) also
/// takes in the `blanks` blank lines that follow; `None` when those are too many.
pub(super) fn body(text: &str, style: Style, keep: bool, blanks: usize) -> Option<Vec<String>> {
    let pad = " ".repeat(style.indent);
    let mut out: Vec<String> = Vec::new();
    // Folding joins two lines at one break, except around an indented line.
    let folds = |l: &str| style.folded && !l.is_empty() && !l.starts_with([' ', '\t']);
    let mut last = "";
    for line in text.trim_end_matches('\n').split('\n') {
        if folds(line) && folds(last) {
            out.push(String::new());
        }
        out.push(if line.is_empty() { String::new() } else { format!("{pad}{line}") });
        if !line.is_empty() {
            last = line;
        }
    }
    if keep {
        let extra = trailing_newlines(text).saturating_sub(1).checked_sub(blanks)?;
        out.extend(std::iter::repeat_n(String::new(), extra));
    }
    Some(out)
}

pub(super) fn single_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

pub(super) fn double_quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{feff}' | '\u{2028}' | '\u{2029}' => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
