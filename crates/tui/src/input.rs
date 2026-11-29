//! Terminal input read as bytes and decoded to the key names of
//! [`crate::keys`].
//!
//! crossterm's parser cannot report `alt+[` (`ESC [` with nothing after
//! it waits for the rest of a CSI sequence and is then dropped) or
//! `alt+shift+tab` (`ESC ESC [ Z` reads as `esc`, `[`, `Z`), which the
//! New Task form binds. This reader decodes
//! each read on its own: an escape sequence that ends with the read is
//! complete. Waiting is done on the stdin descriptor's readiness, and the
//! read itself runs on the render thread, so nothing reads the terminal
//! while an editor or tmux attach owns it. When stdin cannot be watched,
//! crossterm's events are used instead.

use crate::keys;
use crossterm::event::{self, Event, KeyEventKind};
use std::collections::VecDeque;
use std::fs::File;
use std::io::Read;
use std::os::fd::AsFd;
use std::time::Duration;
use tokio::io::unix::AsyncFd;

/// Bytes read at once; a longer burst is read on the next call.
const CHUNK: usize = 4096;

pub(crate) struct Input {
    runtime: tokio::runtime::Runtime,
    /// An unbuffered duplicate of stdin, so no bytes wait in a buffer
    /// that readiness does not see.
    fd: Option<AsyncFd<File>>,
    queued: VecDeque<String>,
}

impl Input {
    pub(crate) fn new() -> Result<Input, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let mut input = Input { runtime, fd: None, queued: VecDeque::new() };
        input.reset();
        Ok(input)
    }

    /// Watches stdin afresh, dropping readiness left over from a program
    /// that used the terminal meanwhile.
    pub(crate) fn reset(&mut self) {
        self.fd = None;
        let _guard = self.runtime.enter();
        self.fd = std::io::stdin().as_fd().try_clone_to_owned().ok().and_then(|owned| watch(File::from(owned)));
    }

    /// The next key, waiting up to `timeout`; `None` when none arrived.
    pub(crate) fn next(&mut self, timeout: Duration) -> std::io::Result<Option<String>> {
        if let Some(key) = self.queued.pop_front() {
            return Ok(Some(key));
        }
        let Some(fd) = &self.fd else {
            return crossterm_key(timeout);
        };
        let ready = self.runtime.block_on(async { tokio::time::timeout(timeout, fd.readable()).await });
        let Ok(guard) = ready else {
            return Ok(None);
        };
        let mut guard = guard?;
        let mut buf = [0u8; CHUNK];
        let mut file: &File = guard.get_inner();
        let n = file.read(&mut buf)?;
        if n < CHUNK {
            guard.clear_ready();
        }
        self.queued.extend(decode_bytes(buf.get(..n).unwrap_or_default()));
        Ok(self.queued.pop_front())
    }
}

/// Registers an owned descriptor for readiness. The deprecation is about
/// a registered descriptor closed by someone else; the `File` owns it.
#[expect(deprecated, reason = "AsyncFd owns the File, so its descriptor cannot close while registered")]
fn watch(file: File) -> Option<AsyncFd<File>> {
    AsyncFd::new(file).ok()
}

fn crossterm_key(timeout: Duration) -> std::io::Result<Option<String>> {
    if event::poll(timeout)?
        && let Event::Key(key) = event::read()?
        && key.kind == KeyEventKind::Press
    {
        return Ok(keys::decode(key));
    }
    Ok(None)
}

/// Every key in one read.
pub(crate) fn decode_bytes(mut b: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let (key, used) = decode_one(b);
        if let Some(key) = key {
            out.push(key);
        }
        b = b.get(used.max(1)..).unwrap_or_default();
    }
    out
}

/// The first key in `b` and the bytes it used.
fn decode_one(b: &[u8]) -> (Option<String>, usize) {
    match b {
        [0x1b] => (Some("esc".to_owned()), 1),
        [0x1b, tail @ ..] if tail.first() == Some(&0x1b) => match sequence(tail) {
            // `ESC` before a sequence is alt on that key.
            Some((key, used)) => (key.map(|k| alt(&k)), used + 1),
            None => (Some("esc".to_owned()), 1),
        },
        [0x1b, b'[' | b'O', ..] => match sequence(b) {
            Some((key, used)) => (key, used),
            // A lone `ESC [` or `ESC O` is alt on the bracket or letter.
            None if b.len() == 2 => (b.get(1).map(|c| alt(&char::from(*c).to_string())), 2),
            None => (None, b.len()),
        },
        [0x1b, rest @ ..] => {
            let (key, used) = plain(rest);
            (key.map(|k| alt(&k)), used + 1)
        }
        _ => plain(b),
    }
}

/// `alt+` on a key; a shifted letter keeps its case (`alt+W`).
fn alt(key: &str) -> String {
    format!("alt+{key}")
}

/// A key without escape: a control byte or one UTF-8 character.
fn plain(b: &[u8]) -> (Option<String>, usize) {
    let Some(&first) = b.first() else {
        return (None, 0);
    };
    let name = match first {
        b'\r' => "enter".to_owned(),
        b'\t' => "tab".to_owned(),
        0x7f => "backspace".to_owned(),
        0x00 => "ctrl+@".to_owned(),
        0x01..=0x1a => format!("ctrl+{}", char::from(first - 1 + b'a')),
        0x1c => "ctrl+\\".to_owned(),
        0x1d => "ctrl+]".to_owned(),
        0x1e => "ctrl+^".to_owned(),
        0x1f => "ctrl+_".to_owned(),
        _ => {
            let len = utf8_len(first).min(b.len());
            let s = b.get(..len).and_then(|s| std::str::from_utf8(s).ok());
            return (s.map(str::to_owned), len);
        }
    };
    (Some(name), 1)
}

fn utf8_len(first: u8) -> usize {
    match first {
        0xf0..=0xff => 4,
        0xe0..=0xef => 3,
        0xc0..=0xdf => 2,
        _ => 1,
    }
}

/// A complete CSI (`ESC [`) or SS3 (`ESC O`) sequence at the start of
/// `b`: its key, if known, and its length. `None` when `b` holds no
/// complete sequence.
fn sequence(b: &[u8]) -> Option<(Option<String>, usize)> {
    let (&intro, body) = match b {
        [0x1b, intro, body @ ..] => (intro, body),
        _ => return None,
    };
    if intro == b'O' {
        let &fin = body.first()?;
        let name = match fin {
            b'A' => Some("up"),
            b'B' => Some("down"),
            b'C' => Some("right"),
            b'D' => Some("left"),
            b'H' => Some("home"),
            b'F' => Some("end"),
            _ => None,
        };
        return Some((name.map(str::to_owned), 3));
    }
    if intro != b'[' {
        return None;
    }
    let end = body.iter().position(|c| (0x40..=0x7e).contains(c))?;
    let params = std::str::from_utf8(body.get(..end)?).ok()?;
    let &fin = body.get(end)?;
    Some((csi_key(params, fin), end + 3))
}

fn csi_key(params: &str, fin: u8) -> Option<String> {
    let mut parts = params.split(';');
    let first = parts.next().unwrap_or_default();
    let modifier: u8 = parts.next().and_then(|m| m.parse().ok()).unwrap_or(1);
    let base = match fin {
        b'A' => "up",
        b'B' => "down",
        b'C' => "right",
        b'D' => "left",
        b'H' => "home",
        b'F' => "end",
        b'Z' => return Some("shift+tab".to_owned()),
        // `CSI 13 ; m u`: enter with modifiers, from terminals that report it.
        b'u' if first == "13" => "enter",
        b'~' => match first {
            "1" | "7" => "home",
            "4" | "8" => "end",
            "3" => "delete",
            "5" => "pgup",
            "6" => "pgdown",
            _ => return None,
        },
        _ => return None,
    };
    // xterm modifiers: 1 + (shift 1, alt 2, ctrl 4).
    let bits = modifier.saturating_sub(1);
    let mut name = String::new();
    if bits & 4 != 0 {
        name.push_str("ctrl+");
    }
    if bits & 1 != 0 {
        name.push_str("shift+");
    }
    name.push_str(base);
    Some(if bits & 2 != 0 { alt(&name) } else { name })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(b: &[u8]) -> Vec<String> {
        decode_bytes(b)
    }

    #[test]
    fn decodes_key_names() {
        assert_eq!(keys(b"\x1b["), ["alt+["]);
        assert_eq!(keys(b"\x1b]"), ["alt+]"]);
        assert_eq!(keys(b"\x1b\x1b[Z"), ["alt+shift+tab"]);
        assert_eq!(keys(b"\x1b[Z"), ["shift+tab"]);
        assert_eq!(keys(b"\x1b[13;2u"), ["shift+enter"]);
        assert_eq!(keys(b"\x1b\r"), ["alt+enter"]);
        assert_eq!(keys(b"\x1b\t"), ["alt+tab"]);
        assert_eq!(keys(b"\x1b"), ["esc"]);
        assert_eq!(keys(b"\x1bW"), ["alt+W"]);
        assert_eq!(keys(b"\x1b[A\x1b[1;5D\x1b[1;3C"), ["up", "ctrl+left", "alt+right"]);
        assert_eq!(keys(b"\x1b[5~\x1b[6~\x1b[3~\x1b[1~\x1b[4~"), ["pgup", "pgdown", "delete", "home", "end"]);
        assert_eq!(keys(b"\x1bOA"), ["up"]);
        assert_eq!(keys(b"\x08\x7f\r\n\t"), ["ctrl+h", "backspace", "enter", "ctrl+j", "tab"]);
        assert_eq!(keys(b"\x07"), ["ctrl+g"]);
        assert_eq!(keys("a✈".as_bytes()), ["a", "✈"]);
        assert_eq!(keys(b"\x1b\x1b"), ["esc", "esc"]);
    }
}
