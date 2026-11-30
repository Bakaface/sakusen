//! Terminal key events decoded to the key names the screens bind (`up`,
//! `ctrl+d`, `alt+b`, `esc`, a printable
//! character as itself).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub(crate) fn decode(ev: KeyEvent) -> Option<String> {
    let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
    let alt = ev.modifiers.contains(KeyModifiers::ALT);
    let base = match ev.code {
        KeyCode::Char(c) if ctrl => format!("ctrl+{}", c.to_ascii_lowercase()),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Backspace if ctrl => "ctrl+h".to_owned(),
        KeyCode::Backspace => "backspace".to_owned(),
        KeyCode::Up if ctrl => "ctrl+up".to_owned(),
        KeyCode::Down if ctrl => "ctrl+down".to_owned(),
        KeyCode::Left if ctrl => "ctrl+left".to_owned(),
        KeyCode::Right if ctrl => "ctrl+right".to_owned(),
        KeyCode::Home if ctrl => "ctrl+home".to_owned(),
        KeyCode::End if ctrl => "ctrl+end".to_owned(),
        KeyCode::Up => "up".to_owned(),
        KeyCode::Down => "down".to_owned(),
        KeyCode::Left => "left".to_owned(),
        KeyCode::Right => "right".to_owned(),
        KeyCode::PageUp => "pgup".to_owned(),
        KeyCode::PageDown => "pgdown".to_owned(),
        KeyCode::Home => "home".to_owned(),
        KeyCode::End => "end".to_owned(),
        KeyCode::Esc => "esc".to_owned(),
        KeyCode::Enter => "enter".to_owned(),
        KeyCode::Tab => "tab".to_owned(),
        KeyCode::BackTab if alt => return Some("alt+shift+tab".to_owned()),
        KeyCode::BackTab => "shift+tab".to_owned(),
        KeyCode::Delete => "delete".to_owned(),
        _ => return None,
    };
    Some(if alt { format!("alt+{base}") } else { base })
}

/// A single printable ASCII character, as typed into an input.
pub(crate) fn printable(key: &str) -> Option<char> {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if (' '..='~').contains(&c) => Some(c),
        _ => None,
    }
}

/// Removes the last word and the spaces after it (`ctrl+w`).
pub(crate) fn delete_word_backward(s: &str) -> String {
    let trimmed = s.trim_end_matches(' ');
    match trimmed.rfind(' ') {
        Some(i) => trimmed.get(..=i).unwrap_or_default().to_owned(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_names() {
        let k = |code, m| decode(KeyEvent::new(code, m));
        assert_eq!(k(KeyCode::Char('d'), KeyModifiers::CONTROL).as_deref(), Some("ctrl+d"));
        assert_eq!(k(KeyCode::Char('h'), KeyModifiers::CONTROL).as_deref(), Some("ctrl+h"));
        assert_eq!(k(KeyCode::Char('G'), KeyModifiers::SHIFT).as_deref(), Some("G"));
        assert_eq!(k(KeyCode::Char('b'), KeyModifiers::ALT).as_deref(), Some("alt+b"));
        assert_eq!(k(KeyCode::PageDown, KeyModifiers::NONE).as_deref(), Some("pgdown"));
        assert_eq!(k(KeyCode::Left, KeyModifiers::CONTROL).as_deref(), Some("ctrl+left"));
        assert_eq!(k(KeyCode::Left, KeyModifiers::ALT).as_deref(), Some("alt+left"));
        assert_eq!(k(KeyCode::Char('W'), KeyModifiers::ALT | KeyModifiers::SHIFT).as_deref(), Some("alt+W"));
        assert_eq!(k(KeyCode::BackTab, KeyModifiers::ALT).as_deref(), Some("alt+shift+tab"));
        assert_eq!(printable("q"), Some('q'));
        assert_eq!(printable("esc"), None);
    }
}
