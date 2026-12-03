//! Single-line and prompt text editing: key handling, cursor movement and cursor drawing.

use super::LIMIT;
use crate::chrome;
use crate::style;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui_textarea::{CursorMove, TextArea};

/// A character the user typed, as opposed to a bound key.
fn typed(key: &str) -> Option<char> {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() => Some(c),
        _ => None,
    }
}

fn word_left(chars: &[char], mut col: usize) -> usize {
    while col > 0 && chars.get(col - 1).is_some_and(|c| c.is_whitespace()) {
        col -= 1;
    }
    while col > 0 && chars.get(col - 1).is_some_and(|c| !c.is_whitespace()) {
        col -= 1;
    }
    col
}

fn word_right(chars: &[char], mut col: usize) -> usize {
    while chars.get(col).is_some_and(|c| c.is_whitespace()) {
        col += 1;
    }
    while chars.get(col).is_some_and(|c| !c.is_whitespace()) {
        col += 1;
    }
    col
}

/// Edits one line of text at a cursor. `None` when the key is not an
/// editing key.
fn edit_line(chars: &mut Vec<char>, col: &mut usize, key: &str, limit: usize) -> Option<()> {
    match key {
        "backspace" => {
            if *col > 0 {
                *col -= 1;
                chars.remove(*col);
            }
        }
        "left" | "ctrl+b" => *col = col.saturating_sub(1),
        "right" | "ctrl+f" => *col = (*col + 1).min(chars.len()),
        "home" | "ctrl+a" => *col = 0,
        "end" | "ctrl+e" => *col = chars.len(),
        "alt+left" | "ctrl+left" | "alt+b" => *col = word_left(chars, *col),
        "alt+right" | "ctrl+right" | "alt+f" => *col = word_right(chars, *col),
        "delete" | "ctrl+d" => {
            if *col < chars.len() {
                chars.remove(*col);
            }
        }
        "ctrl+k" => chars.truncate(*col),
        "ctrl+u" => {
            chars.drain(..*col);
            *col = 0;
        }
        "ctrl+w" | "alt+backspace" => {
            let start = word_left(chars, *col);
            chars.drain(start..*col);
            *col = start;
        }
        "alt+delete" | "alt+d" => {
            let end = word_right(chars, *col);
            chars.drain(*col..end);
        }
        _ => {
            let c = typed(key)?;
            if chars.len() < limit {
                chars.insert(*col, c);
                *col += 1;
            }
        }
    }
    Some(())
}

/// A single-line field with a placeholder.
#[derive(Debug, Clone, Default)]
pub(crate) struct LineInput {
    chars: Vec<char>,
    cursor: usize,
    placeholder: String,
}

impl LineInput {
    pub(super) fn new(placeholder: &str) -> LineInput {
        LineInput { placeholder: placeholder.to_owned(), ..LineInput::default() }
    }

    pub(crate) fn value(&self) -> String {
        self.chars.iter().collect()
    }

    pub(super) fn set(&mut self, value: &str) {
        self.chars = value.chars().take(LIMIT).collect();
        self.cursor = self.chars.len();
    }

    pub(super) fn key(&mut self, key: &str) -> bool {
        edit_line(&mut self.chars, &mut self.cursor, key, LIMIT).is_some()
    }

    /// The value scrolled to keep the cursor in `width` columns, or the
    /// placeholder in `subtle`.
    pub(super) fn spans(&self, width: usize, focused: bool) -> Vec<Span<'static>> {
        let width = width.max(1);
        if self.chars.is_empty() {
            let clipped = chrome::clip(Line::raw(self.placeholder.clone()), width);
            let shown: String = clipped.spans.iter().map(|s| s.content.as_ref()).collect();
            let mut chars = shown.chars();
            let first = chars.next().map_or(" ".to_owned(), String::from);
            let first_style = if focused { Style::new().add_modifier(Modifier::REVERSED) } else { style::subtle() };
            return vec![Span::styled(first, first_style), Span::styled(chars.collect::<String>(), style::subtle())];
        }
        // The widest run of chars around the cursor that fits `width`
        // columns, cursor cell included, starting as far left as it can.
        let cell = |i: usize| self.chars.get(i).map_or(1, |c| chrome::char_width(*c));
        let mut used = cell(self.cursor);
        let mut start = self.cursor;
        while start > 0 && used + cell(start - 1) <= width {
            start -= 1;
            used += cell(start);
        }
        let mut end = (self.cursor + 1).min(self.chars.len());
        while end < self.chars.len() && used + cell(end) <= width {
            used += cell(end);
            end += 1;
        }
        let shown = self.chars.get(start..end).unwrap_or_default();
        if !focused {
            return vec![Span::styled(shown.iter().collect::<String>(), style::fg())];
        }
        cursor_spans(shown, self.cursor - start, style::fg())
    }
}

/// Spans of `chars` with the cell at `at` drawn as the cursor; a cursor
/// past the end is a reversed space.
pub(super) fn cursor_spans(chars: &[char], at: usize, base: Style) -> Vec<Span<'static>> {
    let before: String = chars.iter().take(at).collect();
    let cell = chars.get(at).map_or(" ".to_owned(), char::to_string);
    let after: String = chars.iter().skip(at + 1).collect();
    vec![
        Span::styled(before, base),
        Span::styled(cell, base.add_modifier(Modifier::REVERSED)),
        Span::styled(after, base),
    ]
}

/// The prompt's text, edited through `ratatui-textarea` and drawn by
/// [`Form::render`].
pub(crate) struct Prompt {
    pub(super) area: TextArea<'static>,
}

impl Default for Prompt {
    fn default() -> Prompt {
        Prompt { area: TextArea::new(vec![String::new()]) }
    }
}

pub(super) fn jump(row: usize, col: usize) -> CursorMove {
    CursorMove::Jump(u16::try_from(row).unwrap_or(u16::MAX), u16::try_from(col).unwrap_or(u16::MAX))
}

impl Prompt {
    pub(crate) fn value(&self) -> String {
        self.area.lines().join("\n")
    }

    /// Replaces the text, the cursor at its end.
    pub(crate) fn set(&mut self, value: &str) {
        self.area = TextArea::new(value.split('\n').map(str::to_owned).collect());
        self.area.move_cursor(CursorMove::Bottom);
        self.area.move_cursor(CursorMove::End);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.area.lines().iter().all(String::is_empty) && self.area.lines().len() == 1
    }

    pub(super) fn cursor(&self) -> (usize, usize) {
        let c = self.area.cursor();
        (c.0, c.1)
    }

    pub(super) fn line(&self, row: usize) -> Vec<char> {
        self.area.lines().get(row).map(|l| l.chars().collect()).unwrap_or_default()
    }

    pub(super) fn repeat(&mut self, n: usize, f: fn(&mut TextArea<'static>) -> bool) {
        for _ in 0..n {
            f(&mut self.area);
        }
    }

    /// An editing key; false when the key is not one.
    pub(super) fn key(&mut self, key: &str) -> bool {
        let (row, col) = self.cursor();
        let line = self.line(row);
        match key {
            "ctrl+j" | "shift+enter" | "alt+enter" => self.area.insert_newline(),
            "backspace" => drop(self.area.delete_char()),
            "delete" | "ctrl+d" => drop(self.area.delete_next_char()),
            "left" | "ctrl+b" => self.area.move_cursor(CursorMove::Back),
            "right" | "ctrl+f" => self.area.move_cursor(CursorMove::Forward),
            "up" => self.area.move_cursor(CursorMove::Up),
            "down" => self.area.move_cursor(CursorMove::Down),
            "home" | "ctrl+a" => self.area.move_cursor(CursorMove::Head),
            "end" | "ctrl+e" => self.area.move_cursor(CursorMove::End),
            "alt+left" | "ctrl+left" | "alt+b" => self.area.move_cursor(jump(row, word_left(&line, col))),
            "alt+right" | "ctrl+right" | "alt+f" => self.area.move_cursor(jump(row, word_right(&line, col))),
            "ctrl+k" => self.repeat(line.len().saturating_sub(col), TextArea::delete_next_char),
            "ctrl+u" => self.repeat(col, TextArea::delete_char),
            "ctrl+w" | "alt+backspace" => self.repeat(col - word_left(&line, col), TextArea::delete_char),
            "alt+delete" | "alt+d" => self.repeat(word_right(&line, col) - col, TextArea::delete_next_char),
            _ => match typed(key) {
                Some(c) => self.area.insert_char(c),
                None => return false,
            },
        }
        true
    }

    /// Visual rows at `width` columns: (line, first char, end char), and
    /// the row holding the cursor.
    pub(super) fn rows(&self, width: usize) -> (Vec<(usize, usize, usize)>, usize) {
        let width = width.max(1);
        let (crow, ccol) = self.cursor();
        let mut rows = Vec::new();
        let mut cursor_row = 0;
        for (i, line) in self.area.lines().iter().enumerate() {
            let chars: Vec<char> = line.chars().collect();
            let mut start = 0;
            loop {
                let (mut end, mut w) = (start, 0);
                while let Some(&c) = chars.get(end) {
                    let cw = chrome::char_width(c);
                    if w + cw > width && end > start {
                        break;
                    }
                    w += cw;
                    end += 1;
                }
                if i == crow && ccol >= start && (ccol < end || end == chars.len()) {
                    cursor_row = rows.len();
                }
                rows.push((i, start, end));
                start = end;
                if start >= chars.len() {
                    break;
                }
            }
        }
        (rows, cursor_row)
    }
}
