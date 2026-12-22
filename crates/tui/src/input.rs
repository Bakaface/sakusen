//! Terminal input read as bytes and decoded to the key names of
//! [`crate::keys`] and to the terminal's replies about its theme.
//!
//! crossterm's parser cannot report `alt+[` (`ESC [` with nothing after
//! it waits for the rest of a CSI sequence and is then dropped) or
//! `alt+shift+tab` (`ESC ESC [ Z` reads as `esc`, `[`, `Z`), which the
//! New Task form binds. This reader decodes keys from
//! each read on its own: an escape sequence that ends with the read is
//! complete. Waiting is done on the stdin descriptor's readiness, and the
//! read itself runs on the render thread, so nothing reads the terminal
//! while an editor or tmux attach owns it. When stdin cannot be watched,
//! crossterm's events are used instead.
//!
//! A whole reply is recognised wherever it sits in a read. Only a reply may
//! span reads, and only while [`Decoder::expect_replies`] is on: a read's
//! unfinished tail is then held for a moment. A tail that is also a key
//! (`esc`, `alt+[`, `alt+]`) becomes that key when no reply follows; one
//! that can only be a reply is dropped, never typed.

use crate::keys;
use crate::style::Background;
use crossterm::event::{self, Event as TermEvent, KeyEventKind};
use std::collections::VecDeque;
use std::fs::File;
use std::io::Read;
use std::os::fd::AsFd;
use std::time::{Duration, Instant};
use tokio::io::unix::AsyncFd;

/// Bytes read at once; a longer burst is read on the next call.
const CHUNK: usize = 4096;
/// How long a tail that is also a key waits for the rest of a reply.
const HOLD_KEY: Duration = Duration::from_millis(25);
/// How long the start of a reply waits for its end.
const HOLD_REPLY: Duration = Duration::from_millis(500);
/// The longest unfinished reply held.
const HOLD_BYTES: usize = 64;
/// The shortest wait while a tail is held, so bytes that already arrived
/// are read before the tail expires.
const MIN_WAIT: Duration = Duration::from_millis(1);

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const OSC_11: &[u8] = b"\x1b]11;";
const CSI_PRIVATE: &[u8] = b"\x1b[?";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    /// A key press, by its name in [`crate::keys`].
    Key(String),
    /// The terminal's background, in reply to an OSC 11 query.
    Background(Background),
    /// The terminal's new colour scheme, reported under private mode 2031.
    Scheme(Background),
    /// A device attributes (DA1) reply. Every terminal answers DA1, so it
    /// ends the wait for replies queried before it.
    Attributes,
}

pub(crate) struct Input {
    runtime: tokio::runtime::Runtime,
    /// An unbuffered duplicate of stdin, so no bytes wait in a buffer
    /// that readiness does not see.
    fd: Option<AsyncFd<File>>,
    queued: VecDeque<Event>,
    decoder: Decoder,
}

impl Input {
    pub(crate) fn new() -> Result<Input, String> {
        Input::on(stdin_file())
    }

    /// Input read from `file`, or from crossterm when it cannot be watched.
    fn on(file: Option<File>) -> Result<Input, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let mut input = Input { runtime, fd: None, queued: VecDeque::new(), decoder: Decoder::default() };
        input.watch(file);
        Ok(input)
    }

    fn watch(&mut self, file: Option<File>) {
        self.fd = None;
        let _guard = self.runtime.enter();
        self.fd = file.and_then(watch);
    }

    /// Watches stdin afresh, dropping readiness and held bytes left over
    /// from before a program that used the terminal meanwhile.
    pub(crate) fn reset(&mut self) {
        self.reset_on(stdin_file());
    }

    fn reset_on(&mut self, file: Option<File>) {
        self.decoder.held = None;
        self.watch(file);
    }

    /// Whether stdin is read here rather than through crossterm, whose
    /// events cannot carry the terminal's replies.
    pub(crate) fn watching(&self) -> bool {
        self.fd.is_some()
    }

    /// Whether to hold a read's unfinished tail for the rest of a reply.
    pub(crate) fn expect_replies(&mut self, on: bool) {
        self.decoder.expect_replies = on;
    }

    /// The next event, waiting up to `timeout`; `None` when none arrived,
    /// possibly before `timeout` when held bytes came to nothing.
    pub(crate) fn next(&mut self, timeout: Duration) -> std::io::Result<Option<Event>> {
        if let Some(event) = self.queued.pop_front() {
            return Ok(Some(event));
        }
        let Some(fd) = &self.fd else {
            return Ok(crossterm_key(timeout)?.map(Event::Key));
        };
        let wait = match self.decoder.deadline() {
            Some(at) => timeout.min(at.saturating_duration_since(Instant::now()).max(MIN_WAIT)),
            None => timeout,
        };
        let ready = self.runtime.block_on(async { tokio::time::timeout(wait, fd.readable()).await });
        let Ok(guard) = ready else {
            self.queued.extend(self.decoder.expire(Instant::now()));
            return Ok(self.queued.pop_front());
        };
        let mut guard = guard?;
        let mut buf = [0u8; CHUNK];
        let mut file: &File = guard.get_inner();
        let n = file.read(&mut buf)?;
        if n < CHUNK {
            guard.clear_ready();
        }
        self.queued.extend(self.decoder.feed(buf.get(..n).unwrap_or_default(), Instant::now()));
        Ok(self.queued.pop_front())
    }

    /// Reads until the terminal's [`Event::Attributes`] or `timeout`, and
    /// returns the last background it reported. Keys typed meanwhile stay
    /// queued in order.
    pub(crate) fn query(&mut self, timeout: Duration) -> std::io::Result<Option<Background>> {
        let deadline = Instant::now() + timeout;
        let mut seen = None;
        let mut typed = VecDeque::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match self.next(left)? {
                Some(Event::Background(b) | Event::Scheme(b)) => seen = Some(b),
                Some(Event::Attributes) => break,
                Some(key @ Event::Key(_)) => typed.push_back(key),
                None => {}
            }
        }
        typed.append(&mut self.queued);
        self.queued = typed;
        Ok(seen)
    }
}

fn stdin_file() -> Option<File> {
    std::io::stdin().as_fd().try_clone_to_owned().ok().map(File::from)
}

/// Registers an owned descriptor for readiness. The deprecation is about
/// a registered descriptor closed by someone else; the `File` owns it.
#[expect(deprecated, reason = "AsyncFd owns the File, so its descriptor cannot close while registered")]
fn watch(file: File) -> Option<AsyncFd<File>> {
    AsyncFd::new(file).ok()
}

fn crossterm_key(timeout: Duration) -> std::io::Result<Option<String>> {
    if event::poll(timeout)?
        && let TermEvent::Key(key) = event::read()?
        && key.kind == KeyEventKind::Press
    {
        return Ok(keys::decode(key));
    }
    Ok(None)
}

/// What an unfinished tail of a read can still become.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tail {
    /// A key by itself, or the start of a reply.
    Ambiguous,
    /// Only a reply.
    Started,
}

/// How bytes that start with `ESC` read as a terminal reply. Offsets count
/// from that `ESC`.
#[derive(Debug, PartialEq, Eq)]
enum Reply {
    /// Not a reply.
    No,
    /// A whole reply and its length; no event when it says nothing usable.
    Whole(Option<Event>, usize),
    /// The bytes end inside what may be a reply.
    Unfinished(Tail),
    /// A reply cut short by the byte at this offset.
    Cut(usize),
    /// Another private CSI sequence, whose first byte that no reply holds is
    /// at this offset.
    Foreign(usize),
}

/// Reads the start of `b` as a terminal reply.
fn reply(b: &[u8]) -> Reply {
    if b.is_empty() {
        return Reply::No;
    }
    if let Some(body) = b.strip_prefix(OSC_11) {
        let Some(end) = body.iter().position(|c| !(0x20..=0x7e).contains(c)) else {
            return Reply::Unfinished(Tail::Started);
        };
        let at = OSC_11.len() + end;
        let event = || osc_background(body.get(..end).unwrap_or_default()).map(Event::Background);
        return match (body.get(end), body.get(end + 1)) {
            (Some(&BEL), _) => Reply::Whole(event(), at + 1),
            (Some(&ESC), Some(b'\\')) => Reply::Whole(event(), at + 2),
            (Some(&ESC), None) => Reply::Unfinished(Tail::Started),
            _ => Reply::Cut(at),
        };
    }
    if let Some(body) = b.strip_prefix(CSI_PRIVATE) {
        let Some(end) = body.iter().position(|c| !(0x30..=0x3f).contains(c)) else {
            return Reply::Unfinished(Tail::Started);
        };
        let at = CSI_PRIVATE.len() + end;
        return match body.get(end) {
            Some(b'c') => Reply::Whole(Some(Event::Attributes), at + 1),
            Some(b'n') => {
                let scheme = match body.get(..end) {
                    Some(b"997;1") => Some(Background::Dark),
                    Some(b"997;2") => Some(Background::Light),
                    _ => None,
                };
                Reply::Whole(scheme.map(Event::Scheme), at + 1)
            }
            Some(0x20..=0x7e) => Reply::Foreign(at),
            _ => Reply::Cut(at),
        };
    }
    if OSC_11.starts_with(b) || CSI_PRIVATE.starts_with(b) {
        return Reply::Unfinished(Tail::Ambiguous);
    }
    Reply::No
}

/// The background in an OSC 11 reply's `rgb:R/G/B`, 1 to 4 hex digits per
/// channel.
fn osc_background(body: &[u8]) -> Option<Background> {
    let mut channels = std::str::from_utf8(body).ok()?.strip_prefix("rgb:")?.split('/').map(|c| {
        let hex = (1..=4).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_hexdigit());
        let value = u16::from_str_radix(c, 16).ok().filter(|_| hex)?;
        let max = u16::MAX >> (16 - 4 * c.len());
        Some(f64::from(value) / f64::from(max))
    });
    let rgb = [channels.next()??, channels.next()??, channels.next()??];
    channels.next().is_none().then(|| Background::from_rgb(rgb))
}

/// The unfinished tail of the last reads.
struct Held {
    /// One entry per read, so an expired tail decodes as if never held.
    reads: Vec<Vec<u8>>,
    tail: Tail,
    deadline: Instant,
}

/// Turns reads into events. Time comes in with each call.
#[derive(Default)]
pub(crate) struct Decoder {
    /// Whether the terminal was asked for replies. When off, nothing is
    /// held.
    expect_replies: bool,
    held: Option<Held>,
}

impl Decoder {
    /// When [`Decoder::expire`] is due.
    fn deadline(&self) -> Option<Instant> {
        self.held.as_ref().map(|h| h.deadline)
    }

    /// The events of one read.
    fn feed(&mut self, read: &[u8], now: Instant) -> Vec<Event> {
        let mut out = Vec::new();
        self.feed_into(read, now, &mut out);
        out
    }

    /// Gives up on a held tail whose time ran out.
    fn expire(&mut self, now: Instant) -> Vec<Event> {
        let mut out = Vec::new();
        if let Some(held) = self.held.take_if(|h| h.deadline <= now) {
            held.release(&mut out);
        }
        out
    }

    fn feed_into(&mut self, mut read: &[u8], now: Instant, out: &mut Vec<Event>) {
        if let Some(held) = self.held.take() {
            let mut joined = held.reads.concat();
            let before = joined.len();
            joined.extend_from_slice(read);
            match reply(&joined) {
                Reply::Whole(event, used) => {
                    out.extend(event);
                    read = read.get(used.saturating_sub(before)..).unwrap_or_default();
                }
                // Past the deadline only a whole reply still counts.
                _ if held.deadline <= now => held.release(out),
                Reply::Unfinished(tail) => {
                    self.hold(Some(held), read, tail, now);
                    return;
                }
                Reply::Cut(at) | Reply::Foreign(at) if held.tail == Tail::Started => {
                    if at < before {
                        // An `ESC` held as the reply's end starts something
                        // else.
                        self.scan(joined.get(at..before).unwrap_or_default(), now, out);
                        return self.feed_into(read, now, out);
                    }
                    read = read.get(at - before..).unwrap_or_default();
                }
                _ => held.release(out),
            }
        }
        self.scan(read, now, out);
    }

    /// Decodes `b` with nothing held.
    fn scan(&mut self, mut b: &[u8], now: Instant, out: &mut Vec<Event>) {
        while !b.is_empty() {
            let next = (0..b.len()).find(|&i| match reply(b.get(i..).unwrap_or_default()) {
                Reply::Whole(..) => true,
                Reply::Unfinished(_) | Reply::Cut(_) => self.expect_replies,
                Reply::No | Reply::Foreign(_) => false,
            });
            let (typed, rest) = b.split_at(next.unwrap_or(b.len()));
            out.extend(decode_bytes(typed).into_iter().map(Event::Key));
            b = match reply(rest) {
                Reply::Whole(event, used) => {
                    out.extend(event);
                    rest.get(used..).unwrap_or_default()
                }
                Reply::Cut(at) => rest.get(at..).unwrap_or_default(),
                Reply::Unfinished(tail) => return self.hold(None, rest, tail, now),
                Reply::No | Reply::Foreign(_) => return,
            };
        }
    }

    /// Holds `read` after what is `held` already, unless that is too long.
    fn hold(&mut self, held: Option<Held>, read: &[u8], tail: Tail, now: Instant) {
        let deadline = match &held {
            Some(h) if h.tail == tail => h.deadline,
            _ => now + if tail == Tail::Started { HOLD_REPLY } else { HOLD_KEY },
        };
        let mut reads = held.map(|h| h.reads).unwrap_or_default();
        reads.push(read.to_vec());
        if reads.iter().map(Vec::len).sum::<usize>() <= HOLD_BYTES {
            self.held = Some(Held { reads, tail, deadline });
        }
    }
}

impl Held {
    /// The keys a tail stands for when no reply came of it.
    fn release(self, out: &mut Vec<Event>) {
        if self.tail == Tail::Ambiguous {
            out.extend(self.reads.iter().flat_map(|r| decode_bytes(r)).map(Event::Key));
        }
    }
}

/// Every key in one read.
fn decode_bytes(mut b: &[u8]) -> Vec<String> {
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
pub(crate) mod tests {
    use super::*;
    use std::io::Write;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    const LIGHT_ST: &[u8] = b"\x1b]11;rgb:ffff/ffff/f8f8\x1b\\";
    const DA1: &[u8] = b"\x1b[?1;2;4c";
    const LIGHT: Event = Event::Background(Background::Light);
    const DARK: Event = Event::Background(Background::Dark);

    fn decoder(expect_replies: bool) -> Decoder {
        Decoder { expect_replies, held: None }
    }

    fn key(name: &str) -> Event {
        Event::Key(name.to_owned())
    }

    /// Every event of these reads, then of waiting out any hold.
    fn events(expect_replies: bool, reads: &[&[u8]]) -> Vec<Event> {
        let mut d = decoder(expect_replies);
        let now = Instant::now();
        let mut out: Vec<Event> = reads.iter().flat_map(|r| d.feed(r, now)).collect();
        out.extend(d.expire(now + HOLD_REPLY));
        out
    }

    #[test]
    fn decodes_key_names() {
        let cases: [(&[u8], &[&str]); 16] = [
            (b"\x1b[", &["alt+["]),
            (b"\x1b]", &["alt+]"]),
            (b"\x1b\x1b[Z", &["alt+shift+tab"]),
            (b"\x1b[Z", &["shift+tab"]),
            (b"\x1b[13;2u", &["shift+enter"]),
            (b"\x1b\r", &["alt+enter"]),
            (b"\x1b\t", &["alt+tab"]),
            (b"\x1b", &["esc"]),
            (b"\x1bW", &["alt+W"]),
            (b"\x1b[A\x1b[1;5D\x1b[1;3C", &["up", "ctrl+left", "alt+right"]),
            (b"\x1b[5~\x1b[6~\x1b[3~\x1b[1~\x1b[4~", &["pgup", "pgdown", "delete", "home", "end"]),
            (b"\x1bOA", &["up"]),
            (b"\x08\x7f\r\n\t", &["ctrl+h", "backspace", "enter", "ctrl+j", "tab"]),
            (b"\x07", &["ctrl+g"]),
            ("a✈".as_bytes(), &["a", "✈"]),
            (b"\x1b\x1b", &["esc", "esc"]),
        ];
        for (bytes, want) in cases {
            let want: Vec<Event> = want.iter().map(|k| key(k)).collect();
            for expect_replies in [false, true] {
                assert_eq!(events(expect_replies, &[bytes]), want, "{bytes:?} {expect_replies}");
            }
        }
    }

    #[test]
    fn keys_are_never_held_when_no_reply_is_expected() {
        let mut d = decoder(false);
        for (bytes, want) in [(&b"\x1b"[..], "esc"), (b"\x1b[", "alt+["), (b"\x1b]", "alt+]")] {
            assert_eq!(d.feed(bytes, Instant::now()), [key(want)]);
            assert_eq!(d.deadline(), None);
        }
    }

    #[test]
    fn decodes_background_replies() {
        for (body, want) in [
            ("rgb:ffff/ffff/f8f8", Some(LIGHT)),
            ("rgb:FFF/FFF/F8F", Some(LIGHT)),
            ("rgb:ff/ff/f8", Some(LIGHT)),
            ("rgb:f/f/f", Some(LIGHT)),
            ("rgb:0/2b/0036", Some(DARK)),
            ("rgb:0fff/0fff/0fff", Some(DARK)),
            ("rgb:1010/1010/1010", Some(DARK)),
            ("rgb:ffff/ffff", None),
            ("rgb:ff/ff/ff/ff", None),
            ("rgb:fffff/ffff/ffff", None),
            ("rgb:+f/ff/ff", None),
            ("rgb://", None),
            ("rgb:gg/ff/ff", None),
            ("white", None),
            ("", None),
        ] {
            for end in ["\x1b\\", "\x07"] {
                let bytes = format!("\x1b]11;{body}{end}");
                let want: Vec<Event> = want.clone().into_iter().collect();
                for expect_replies in [false, true] {
                    assert_eq!(events(expect_replies, &[bytes.as_bytes()]), want, "{bytes:?}");
                }
            }
        }
    }

    #[test]
    fn decodes_scheme_and_attribute_replies() {
        assert_eq!(events(true, &[b"\x1b[?997;1n"]), [Event::Scheme(Background::Dark)]);
        assert_eq!(events(true, &[b"\x1b[?997;2n"]), [Event::Scheme(Background::Light)]);
        assert_eq!(events(true, &[b"\x1b[?997;3n"]), []);
        assert_eq!(events(true, &[DA1]), [Event::Attributes]);
        assert_eq!(events(true, &[b"\x1b[?2031;1$y"]), [], "another report is swallowed whole");
    }

    #[test]
    fn replies_are_found_among_keys() {
        let all = [LIGHT_ST, b"\x1b[?997;2n", DA1].concat();
        let scheme = Event::Scheme(Background::Light);
        assert_eq!(events(true, &[&all]), [LIGHT, scheme.clone(), Event::Attributes]);
        let mixed = [b"a\x1b[A", LIGHT_ST, b"j\x1b", b"\x1b[?997;2n", b"\x1b[", DA1, b"k"].concat();
        let want = [
            key("a"),
            key("up"),
            LIGHT,
            key("j"),
            key("esc"),
            scheme,
            key("alt+["),
            Event::Attributes,
            key("k"),
        ];
        assert_eq!(events(true, &[&mixed]), want);
        assert_eq!(events(false, &[&mixed]), want);
    }

    #[test]
    fn a_reply_split_anywhere_is_one_event_and_no_keys() {
        for (bytes, want) in [
            (LIGHT_ST, LIGHT),
            (b"\x1b]11;rgb:0/0/0\x07", DARK),
            (b"\x1b[?997;1n", Event::Scheme(Background::Dark)),
            (b"\x1b[?997;2n", Event::Scheme(Background::Light)),
            (DA1, Event::Attributes),
        ] {
            for at in 1..bytes.len() {
                let (a, b) = bytes.split_at(at);
                assert_eq!(events(true, &[a, b]), std::slice::from_ref(&want), "{bytes:?} split at {at}");
                let (before, after) = ([b"x\x1b", a].concat(), [b, b"j"].concat());
                assert_eq!(
                    events(true, &[&before, &after]),
                    [key("x"), key("esc"), want.clone(), key("j")],
                    "{bytes:?} between keys, split at {at}"
                );
            }
            let single: Vec<&[u8]> = bytes.chunks(1).collect();
            assert_eq!(events(true, &single), [want], "{bytes:?} byte by byte");
        }
    }

    #[test]
    fn an_ambiguous_tail_becomes_its_key_in_time() {
        for (bytes, want) in [
            (&b"\x1b"[..], &["esc"][..]),
            (b"\x1b[", &["alt+["]),
            (b"\x1b]", &["alt+]"]),
            (b"\x1b]11", &["alt+]", "1", "1"]),
        ] {
            let mut d = decoder(true);
            let now = Instant::now();
            assert_eq!(d.feed(bytes, now), []);
            assert_eq!(d.expire(now + HOLD_KEY / 2), []);
            let want: Vec<Event> = want.iter().map(|k| key(k)).collect();
            assert_eq!(d.expire(now + HOLD_KEY), want, "{bytes:?}");
            assert_eq!(d.deadline(), None);
        }
    }

    #[test]
    fn keys_in_separate_reads_stay_separate() {
        assert_eq!(events(true, &[b"\x1b", b"j"]), [key("esc"), key("j")]);
        assert_eq!(events(true, &[b"\x1b", b"[", b"A"]), [key("esc"), key("["), key("A")]);
        assert_eq!(events(true, &[b"\x1b", b"\x1b[A"]), [key("esc"), key("up")]);
        assert_eq!(events(true, &[b"\x1b", LIGHT_ST]), [key("esc"), LIGHT]);
    }

    #[test]
    fn a_stale_reply_is_dropped_without_keys() {
        for start in [&b"\x1b]11;rgb:ff"[..], b"\x1b[?997;", b"\x1b]11;rgb:f/f/f\x1b"] {
            let mut d = decoder(true);
            let now = Instant::now();
            assert_eq!(d.feed(start, now), []);
            assert_eq!(d.expire(now + HOLD_REPLY / 2), [], "still waiting");
            assert!(d.deadline().is_some());
            assert_eq!(d.expire(now + HOLD_REPLY), []);
            assert_eq!(d.feed(b"j", now + HOLD_REPLY), [key("j")], "{start:?}");
            // The render loop can be too busy to expire it first.
            assert_eq!(d.feed(start, now), []);
            assert_eq!(d.feed(b"j", now + HOLD_REPLY), [key("j")], "{start:?}");
        }
        let long = [OSC_11, &[b'f'; HOLD_BYTES]].concat();
        assert_eq!(events(true, &[&long, b"j"]), [key("j")]);
    }

    #[test]
    fn a_byte_no_reply_holds_ends_the_reply() {
        assert_eq!(events(true, &[b"\x1b[?99", b"j"]), [key("j")]);
        assert_eq!(events(true, &[b"\x1b]11;rgb:ff", b"\rj"]), [key("enter"), key("j")]);
        assert_eq!(events(true, &[b"\x1b]11;rgb:ff", b"\x1b[A"]), [key("up")]);
        assert_eq!(events(true, &[b"\x1b]11;rgb:ff\x1b", b"j"]), [key("esc"), key("j")]);
        assert_eq!(events(true, &[b"\x1b]11;rgb:ff\x1b", b"[?1c"]), [Event::Attributes]);
        assert_eq!(events(true, &[b"\x1b[?99\x1b[A"]), [key("up")]);
    }

    /// Input over one end of a socket pair, and the terminal's end.
    pub(crate) fn wired() -> (Input, UnixStream) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let mut input = Input::on(Some(File::from(OwnedFd::from(ours)))).unwrap();
        assert!(input.watching());
        input.expect_replies(true);
        (input, theirs)
    }

    const LONG: Duration = Duration::from_secs(20);
    const SHORT: Duration = Duration::from_millis(30);

    #[test]
    fn query_stops_at_the_attributes_and_keeps_typed_keys() {
        let (mut input, mut term) = wired();
        term.write_all(&[b"ab", LIGHT_ST, b"c", DA1, b"d"].concat()).unwrap();
        let start = Instant::now();
        assert_eq!(input.query(LONG).unwrap(), Some(Background::Light));
        assert!(start.elapsed() < LONG / 2);
        for name in ["a", "b", "c", "d"] {
            assert_eq!(input.next(LONG).unwrap(), Some(key(name)));
        }
        term.write_all(DA1).unwrap();
        assert_eq!(input.query(LONG).unwrap(), None, "a terminal without OSC 11");
    }

    #[test]
    fn query_gives_up_and_a_late_reply_still_arrives() {
        let (mut input, mut term) = wired();
        assert_eq!(input.query(SHORT).unwrap(), None);
        term.write_all(LIGHT_ST).unwrap();
        assert_eq!(input.next(LONG).unwrap(), Some(LIGHT));
    }

    #[test]
    fn query_returns_the_last_background_reported() {
        let (mut input, mut term) = wired();
        term.write_all(&[LIGHT_ST, b"\x1b[?997;1n", DA1].concat()).unwrap();
        assert_eq!(input.query(LONG).unwrap(), Some(Background::Dark));
        term.write_all(&[b"\x1b[?997;2n", DA1].concat()).unwrap();
        assert_eq!(input.query(LONG).unwrap(), Some(Background::Light));
    }

    #[test]
    fn reset_drops_held_bytes() {
        let (mut input, mut term) = wired();
        term.write_all(b"\x1b").unwrap();
        assert_eq!(input.next(LONG).unwrap(), None);
        assert!(input.decoder.deadline().is_some());
        let (ours, mut term) = UnixStream::pair().unwrap();
        input.reset_on(Some(File::from(OwnedFd::from(ours))));
        assert_eq!(input.decoder.deadline(), None);
        term.write_all(b"j").unwrap();
        assert_eq!(input.next(LONG).unwrap(), Some(key("j")));
    }

    #[test]
    fn a_held_escape_is_delivered_before_the_timeout() {
        let (mut input, mut term) = wired();
        term.write_all(b"\x1b").unwrap();
        let start = Instant::now();
        let got = std::iter::repeat_with(|| input.next(LONG).unwrap()).find_map(|e| e);
        assert_eq!(got, Some(key("esc")));
        assert!(start.elapsed() < LONG / 2);
    }
}
