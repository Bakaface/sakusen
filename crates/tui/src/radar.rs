//! The radar: the scope's running and waiting tasks as blips on a braille
//! scope with a rotating sweep, beside a contacts panel listing the same
//! tasks. Pure rendering from the list's tasks and a frame counter.

use std::collections::BTreeSet;
use std::f64::consts::TAU;

use proto::task::TaskInfo;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::chrome::{self, Hint, hint, str_width};
use crate::list::{self, ListView};
use crate::overlay;
use crate::routines;
use crate::style;

/// The smallest terminal, in cells, that shows the radar beside the panel.
pub(crate) const MIN_WIDTH: usize = 60;
pub(crate) const MIN_HEIGHT: usize = 20;
/// Frames per sweep turn; 4 s at the animation frame rate.
pub(crate) const TURN_FRAMES: usize = 50;
/// Earlier sweep positions drawn as the fading trail.
const TRAIL: usize = 4;
/// Frames the completion ping ring expands for.
pub(crate) const PING_FRAMES: usize = 10;
/// Ticks a completed or failed task stays on the radar.
pub(crate) const COMPLETED_TICKS: u32 = 2;
pub(crate) const FAILED_TICKS: u32 = 4;
/// The contacts panel's width beside the radar, after a one-cell gap.
const PANEL_WIDTH: usize = 34;
/// Range of a task whose step count is unknown.
const UNKNOWN_RANGE: f64 = 0.55;
/// Bearing nudges tried, each 1/NUDGES of a turn, before a label moves outward.
const NUDGES: usize = 48;
/// Outward steps, each `RANGE_STEP` of the radius, tried once every bearing
/// collides; only blips stacked near the centre need them.
const RANGE_STEPS: usize = 10;
const RANGE_STEP: f64 = 0.1;
/// Frames per half-period of a waiting blip's blink.
const BLINK_FRAMES: usize = 6;

const HINTS: &[Hint] = &[hint("j/k", "select", 1), hint("enter", "details", 1), hint("esc/q", "back", 0)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Running,
    /// Awaiting a human.
    Waiting,
}

impl Kind {
    pub(crate) fn glyph(self) -> &'static str {
        match self {
            Kind::Running => "◆",
            Kind::Waiting => "◇",
        }
    }
}

/// A live task on the radar.
#[derive(Debug, Clone)]
pub(crate) struct Contact {
    pub(crate) id: i64,
    pub(crate) kind: Kind,
    /// The current step's name, `-` when none.
    pub(crate) step: String,
    /// `k/n`, or `-` when the step count is unknown.
    pub(crate) progress: String,
    /// Distance from the centre, a fraction of the radius.
    pub(crate) range: f64,
    /// Activity samples, oldest first; `None` when unavailable.
    pub(crate) activity: Option<Vec<u32>>,
}

/// `(k, n)`: step `k` reached of `n`, or `None` when `n` is unknown.
fn progress_of(list: &ListView, t: &TaskInfo) -> Option<(usize, usize)> {
    let n = if list.global { 0 } else { list.step_counts.get(&t.workflow).copied().unwrap_or(0) };
    (n > 0).then(|| (usize::try_from(t.step_index).unwrap_or(0).saturating_add(1), n))
}

/// The running and waiting tasks of the list's scope, folded and filtered
/// ones included, by ID.
pub(crate) fn contacts(list: &ListView) -> Vec<Contact> {
    let mut out: Vec<Contact> = list
        .all_tasks
        .iter()
        .filter_map(|t| {
            let kind = match list::effective_status(t).as_str() {
                "running" => Kind::Running,
                "awaiting-approval" => Kind::Waiting,
                _ => return None,
            };
            Some(Contact {
                id: t.id,
                kind,
                step: if t.current_step.is_empty() { "-".to_owned() } else { t.current_step.clone() },
                progress: list.step_cell(t),
                range: range(progress_of(list, t)),
                activity: list.activity.get(&t.id).cloned(),
            })
        })
        .collect();
    out.sort_by_key(|c| c.id);
    out
}

/// A task's fixed bearing in turns, clockwise from north. The golden ratio
/// spreads neighbouring IDs apart.
pub(crate) fn bearing(id: i64) -> f64 {
    let b = (id as f64 * 0.618_033_988_75).rem_euclid(1.0);
    if b >= 1.0 { 0.0 } else { b }
}

/// Range from step `k` of `n`: step 1 near the rim, each completed step
/// further in; an unknown count sits mid-range.
pub(crate) fn range(progress: Option<(usize, usize)>) -> f64 {
    match progress {
        Some((k, n)) if n > 0 => {
            let done = k.clamp(1, n) - 1;
            0.9 * (n - done) as f64 / n as f64
        }
        _ => UNKNOWN_RANGE,
    }
}

/// Peak brightness 0..=3 from the newest four activity samples; a task
/// without samples shows at normal brightness, a flat-lined one dim.
pub(crate) fn peak(activity: Option<&[u32]>) -> u8 {
    let Some(samples) = activity else {
        return 2;
    };
    let sum: u64 = samples.iter().rev().take(4).map(|&v| u64::from(v)).sum();
    match sum {
        0 => 1,
        1..=9 => 2,
        _ => 3,
    }
}

/// Brightness `age` frames after the sweep passed, never below 0.
pub(crate) fn level(peak: u8, age: usize) -> u8 {
    let drop = match age {
        0..6 => 0,
        6..15 => 1,
        15..25 => 2,
        _ => 3,
    };
    peak.saturating_sub(drop)
}

/// Frames since the sweep last passed `bearing`.
pub(crate) fn age(bearing: f64, frame: usize) -> usize {
    let pass = ((bearing * TURN_FRAMES as f64).floor() as usize) % TURN_FRAMES;
    (frame % TURN_FRAMES + TURN_FRAMES - pass) % TURN_FRAMES
}

fn level_style(level: u8) -> Style {
    match level {
        0 => style::subtle(),
        1 => style::muted(),
        2 => style::active(),
        _ => style::active().add_modifier(Modifier::BOLD),
    }
}

/// A blip's style: running blips light up as the sweep passes, waiting
/// ones blink amber; without frames both stay at normal brightness.
pub(crate) fn blip_style(kind: Kind, activity: Option<&[u32]>, bearing: f64, frame: Option<usize>) -> Style {
    let waiting = style::accent().add_modifier(Modifier::BOLD);
    match (kind, frame) {
        (Kind::Waiting, Some(f)) if (f / BLINK_FRAMES).is_multiple_of(2) => waiting,
        (Kind::Waiting, Some(_)) => style::subtle(),
        (Kind::Waiting, None) => waiting,
        (Kind::Running, None) => style::active(),
        (Kind::Running, Some(f)) => level_style(level(peak(activity), age(bearing, f))),
    }
}

/// The radar's geometry in braille dots over a `cols`×`rows` cell area.
#[derive(Debug, Clone, Copy)]
struct Geo {
    cols: usize,
    rows: usize,
    cx: f64,
    cy: f64,
    r: f64,
}

impl Geo {
    fn new(cols: usize, rows: usize) -> Geo {
        let (dw, dh) = (cols * 2, rows * 4);
        let d = dw.min(dh).saturating_sub(2);
        Geo {
            cols,
            rows,
            cx: (dw as f64 - 1.0) / 2.0,
            cy: (dh as f64 - 1.0) / 2.0,
            r: (d as f64 - 1.0).max(0.0) / 2.0,
        }
    }

    fn dot(&self, bearing: f64, range: f64) -> (f64, f64) {
        let a = bearing * TAU;
        (self.cx + range * self.r * a.sin(), self.cy - range * self.r * a.cos())
    }

    /// `(row, col)` of the cell holding the point.
    fn cell(&self, bearing: f64, range: f64) -> (usize, usize) {
        let (x, y) = self.dot(bearing, range);
        let col = (x.round().max(0.0) as usize / 2).min(self.cols.saturating_sub(1));
        let row = (y.round().max(0.0) as usize / 4).min(self.rows.saturating_sub(1));
        (row, col)
    }
}

/// A blip's cell and its label's cells: the glyph, a space and the ID, on
/// one row, `start..end`. A label that would pass the right edge sits left
/// of the glyph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Placement {
    pub(crate) id: i64,
    pub(crate) bearing: f64,
    pub(crate) row: usize,
    pub(crate) col: usize,
    pub(crate) left: bool,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

impl Placement {
    /// The labels overlap or touch without a one-cell gap.
    pub(crate) fn collides(&self, other: &Placement) -> bool {
        self.row == other.row && self.start < other.end + 1 && other.start < self.end + 1
    }
}

fn label_at(geo: &Geo, id: i64, bearing: f64, range: f64) -> Placement {
    let (row, col) = geo.cell(bearing, range);
    let idw = id.to_string().len();
    let left = col + 2 + idw > geo.cols && col > idw;
    let (start, end) = if left { (col - 1 - idw, col + 1) } else { (col, col + 2 + idw) };
    Placement { id, bearing, row, col, left, start, end }
}

/// Places `(id, range)` blips in order on a `cols`×`rows` radar; a label
/// colliding with an earlier one has its bearing nudged clockwise, and when
/// every bearing collides, as for blips sharing the centre, its range moves
/// outward.
pub(crate) fn place(blips: &[(i64, f64)], cols: usize, rows: usize) -> Vec<Placement> {
    let geo = Geo::new(cols, rows);
    let mut placed: Vec<Placement> = Vec::new();
    for &(id, range) in blips {
        let base = bearing(id);
        let p = (0..RANGE_STEPS)
            .flat_map(|s| (0..NUDGES).map(move |i| (s, i)))
            .map(|(s, i)| {
                let r = (range + s as f64 * RANGE_STEP).min(1.0);
                label_at(&geo, id, (base + i as f64 / NUDGES as f64).rem_euclid(1.0), r)
            })
            .find(|p| !placed.iter().any(|q| q.collides(p)))
            .unwrap_or_else(|| label_at(&geo, id, base, range));
        placed.push(p);
    }
    placed
}

/// Dot layers by priority; a cell takes its highest layer's style. The
/// trail's layers run down from just below the arm, newest first.
const RING: u8 = 1;
const ARM: u8 = 6;
const PING: u8 = 7;
const TRAIL_NEW: u8 = ARM - 1;
const TRAIL_MID: u8 = ARM - 2;

fn layer_style(layer: u8) -> Style {
    match layer {
        PING => style::success(),
        ARM => style::strong(),
        TRAIL_NEW => style::muted(),
        TRAIL_MID => style::subtle(),
        _ => style::faint(),
    }
}

/// Braille cells under overlaid glyphs.
struct Canvas {
    geo: Geo,
    dots: Vec<(u8, u8)>,
    over: Vec<Option<(char, Style)>>,
}

impl Canvas {
    fn new(geo: Geo) -> Canvas {
        let n = geo.cols * geo.rows;
        Canvas { geo, dots: vec![(0, 0); n], over: vec![None; n] }
    }

    fn set_dot(&mut self, x: f64, y: f64, layer: u8) {
        let (x, y) = (x.round(), y.round());
        if x < 0.0 || y < 0.0 {
            return;
        }
        let (x, y) = (x as usize, y as usize);
        if x >= self.geo.cols * 2 || y >= self.geo.rows * 4 {
            return;
        }
        let bit = match (x % 2, y % 4) {
            (0, 0) => 0x01,
            (0, 1) => 0x02,
            (0, 2) => 0x04,
            (1, 0) => 0x08,
            (1, 1) => 0x10,
            (1, 2) => 0x20,
            (0, _) => 0x40,
            _ => 0x80,
        };
        if let Some(cell) = self.dots.get_mut((y / 4) * self.geo.cols + x / 2) {
            cell.0 |= bit;
            cell.1 = cell.1.max(layer);
        }
    }

    fn circle(&mut self, radius: f64, layer: u8) {
        let n = ((TAU * radius).ceil() as usize * 2).max(8);
        for i in 0..n {
            let a = i as f64 / n as f64 * TAU;
            self.set_dot(self.geo.cx + radius * a.sin(), self.geo.cy - radius * a.cos(), layer);
        }
    }

    fn spoke(&mut self, bearing: f64, layer: u8) {
        let steps = (self.geo.r * 2.0).ceil().max(1.0) as usize;
        for i in 0..=steps {
            let (x, y) = self.geo.dot(bearing, i as f64 / steps as f64);
            self.set_dot(x, y, layer);
        }
    }

    fn crosshair(&mut self) {
        let r = self.geo.r.floor() as usize;
        for d in (0..=r).step_by(2) {
            let d = d as f64;
            for (x, y) in [(d, 0.0), (-d, 0.0), (0.0, d), (0.0, -d)] {
                self.set_dot(self.geo.cx + x, self.geo.cy + y, RING);
            }
        }
    }

    fn put(&mut self, row: usize, col: usize, c: char, style: Style) {
        if row < self.geo.rows && col < self.geo.cols
            && let Some(cell) = self.over.get_mut(row * self.geo.cols + col)
        {
            *cell = Some((c, style));
        }
    }

    fn label(&mut self, p: &Placement, glyph: &str, style: Style) {
        let id = p.id.to_string();
        let id_from = if p.left { p.start } else { p.col + 2 };
        for c in glyph.chars() {
            self.put(p.row, p.col, c, style);
        }
        let gap = if p.left { p.col.saturating_sub(1) } else { p.col + 1 };
        self.put(p.row, gap, ' ', Style::default());
        for (i, c) in id.chars().enumerate() {
            self.put(p.row, id_from + i, c, style);
        }
    }

    fn lines(&self) -> Vec<Line<'static>> {
        (0..self.geo.rows)
            .map(|row| {
                let mut spans: Vec<Span<'static>> = Vec::new();
                let mut run = String::new();
                let mut run_style = Style::default();
                for col in 0..self.geo.cols {
                    let i = row * self.geo.cols + col;
                    let (c, s) = match (self.over.get(i).copied().flatten(), self.dots.get(i).copied()) {
                        (Some(o), _) => o,
                        (None, Some((bits, layer))) if bits > 0 => {
                            (char::from_u32(0x2800 + u32::from(bits)).unwrap_or(' '), layer_style(layer))
                        }
                        // A blank braille cell, so the sweep only swaps braille for braille.
                        _ => ('\u{2800}', Style::default()),
                    };
                    if s != run_style && !run.is_empty() {
                        spans.push(Span::styled(std::mem::take(&mut run), run_style));
                    }
                    run_style = s;
                    run.push(c);
                }
                if !run.is_empty() {
                    spans.push(Span::styled(run, run_style));
                }
                Line::from(spans)
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EchoKind {
    Completed,
    Failed,
}

/// A task that finished while the radar was open, shown for a few ticks.
#[derive(Debug, Clone)]
struct Echo {
    id: i64,
    kind: EchoKind,
    range: f64,
    ttl: u32,
    /// The frame it was seen finishing; `None` while animation is off.
    born: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RadarAction {
    None,
    Back,
    Open(i64),
}

/// The radar screen's state.
#[derive(Debug, Default)]
pub(crate) struct RadarView {
    selected: Option<i64>,
    /// The selection's row, kept so a vanished selection falls to its neighbour.
    index: usize,
    /// Contacts seen while open; only they echo when they finish.
    known: BTreeSet<i64>,
    echoes: Vec<Echo>,
}

impl RadarView {
    pub(crate) fn new(contacts: &[Contact]) -> RadarView {
        RadarView {
            selected: contacts.first().map(|c| c.id),
            index: 0,
            known: contacts.iter().map(|c| c.id).collect(),
            echoes: Vec::new(),
        }
    }

    fn current(&self, contacts: &[Contact]) -> Option<usize> {
        if contacts.is_empty() {
            return None;
        }
        self.selected
            .and_then(|id| contacts.iter().position(|c| c.id == id))
            .or(Some(self.index.min(contacts.len() - 1)))
    }

    fn select(&mut self, contacts: &[Contact], i: Option<usize>) {
        if let Some(i) = i {
            self.index = i;
        }
        self.selected = i.and_then(|i| contacts.get(i)).map(|c| c.id);
    }

    /// A reload: known contacts that completed or failed become echoes, and
    /// the selection follows the new contacts.
    pub(crate) fn sync(&mut self, list: &ListView, frame: Option<usize>) {
        for t in &list.all_tasks {
            if !self.known.contains(&t.id) {
                continue;
            }
            let (kind, range, ttl) = match t.status.as_str() {
                "completed" => (EchoKind::Completed, 0.0, COMPLETED_TICKS),
                "failed" | "merge-failed" => (EchoKind::Failed, range(progress_of(list, t)), FAILED_TICKS),
                _ => continue,
            };
            self.known.remove(&t.id);
            self.echoes.retain(|e| e.id != t.id);
            self.echoes.push(Echo { id: t.id, kind, range, ttl, born: frame });
        }
        let contacts = contacts(list);
        self.known.extend(contacts.iter().map(|c| c.id));
        let cur = self.current(&contacts);
        self.select(&contacts, cur);
    }

    /// One second passed: echoes age and expire.
    pub(crate) fn tick(&mut self) {
        for e in &mut self.echoes {
            e.ttl = e.ttl.saturating_sub(1);
        }
        self.echoes.retain(|e| e.ttl > 0);
    }

    pub(crate) fn key(&mut self, key: &str, contacts: &[Contact]) -> RadarAction {
        let cur = self.current(contacts);
        let last = contacts.len().saturating_sub(1);
        match key {
            "j" | "down" => self.select(contacts, cur.map(|i| (i + 1).min(last))),
            "k" | "up" => self.select(contacts, cur.map(|i| i.saturating_sub(1))),
            "enter" => {
                if let Some(c) = cur.and_then(|i| contacts.get(i)) {
                    return RadarAction::Open(c.id);
                }
            }
            "esc" | "q" => return RadarAction::Back,
            _ => {}
        }
        RadarAction::None
    }

    /// Exactly `height` lines (0 draws at the minimum height), none wider
    /// than `width`: the radar beside the panel, or the panel alone with a
    /// note when the terminal is too small.
    pub(crate) fn render(&self, contacts: &[Contact], frame: Option<usize>, width: usize, height: usize) -> Vec<Line<'static>> {
        let height = if height == 0 { MIN_HEIGHT } else { height };
        let body_rows = height.saturating_sub(2);
        let sel = self.current(contacts);
        let mut body: Vec<Line<'static>> = Vec::new();
        if width >= MIN_WIDTH && height >= MIN_HEIGHT {
            let cols = width - PANEL_WIDTH - 1;
            let radar = self.radar_lines(contacts, sel, frame, cols, body_rows);
            let panel = panel(contacts, sel, PANEL_WIDTH, body_rows);
            for (r, p) in radar.into_iter().zip(panel) {
                let mut spans = r.spans;
                spans.push(Span::raw(" "));
                spans.extend(p.spans);
                body.push(chrome::clip(Line::from(spans), width));
            }
        } else {
            let note = format!("  terminal too small for the radar (needs {MIN_WIDTH}×{MIN_HEIGHT})");
            body.push(chrome::fit(Line::styled(note, style::subtle()), width));
            body.push(Line::raw(""));
            let pw = if width == 0 { PANEL_WIDTH } else { width.saturating_sub(2) };
            for p in panel(contacts, sel, pw, body_rows.saturating_sub(2)) {
                let mut spans = vec![Span::raw("  ")];
                spans.extend(p.spans);
                body.push(chrome::clip(Line::from(spans), width));
            }
        }
        body.resize(body_rows, Line::raw(""));
        let mut lines = vec![header(contacts, width)];
        lines.extend(body);
        lines.push(chrome::footer(HINTS, width));
        lines.truncate(height);
        lines
    }

    fn radar_lines(
        &self,
        contacts: &[Contact],
        sel: Option<usize>,
        frame: Option<usize>,
        cols: usize,
        rows: usize,
    ) -> Vec<Line<'static>> {
        let geo = Geo::new(cols, rows);
        let mut canvas = Canvas::new(geo);
        for f in [1.0, 2.0 / 3.0, 1.0 / 3.0] {
            canvas.circle(geo.r * f, RING);
        }
        canvas.crosshair();
        if let Some(f) = frame {
            for back in (1..=TRAIL).rev() {
                let at = (f + TURN_FRAMES * TRAIL - back) % TURN_FRAMES;
                canvas.spoke(at as f64 / TURN_FRAMES as f64, ARM - back as u8);
            }
            canvas.spoke((f % TURN_FRAMES) as f64 / TURN_FRAMES as f64, ARM);
            for e in self.echoes.iter().filter(|e| e.kind == EchoKind::Completed) {
                if let Some(age) = e.born.map(|b| f.wrapping_sub(b)).filter(|a| *a < PING_FRAMES) {
                    canvas.circle((age + 1) as f64 / PING_FRAMES as f64 * 0.3 * geo.r, PING);
                }
            }
        }
        let (crow, ccol) = geo.cell(0.0, 0.0);
        canvas.put(crow, ccol, '┼', style::faint());
        // Echoes and contacts are placed together, so no label overwrites another.
        let blips: Vec<(i64, f64)> =
            self.echoes.iter().map(|e| (e.id, e.range)).chain(contacts.iter().map(|c| (c.id, c.range))).collect();
        let placed = place(&blips, cols, rows);
        let (echo_at, contact_at) = placed.split_at(self.echoes.len());
        for (e, p) in self.echoes.iter().zip(echo_at) {
            match e.kind {
                EchoKind::Completed => canvas.label(p, "◆", style::success()),
                EchoKind::Failed => canvas.label(p, "✕", style::danger()),
            }
        }
        for (i, (c, p)) in contacts.iter().zip(contact_at).enumerate() {
            let s = if sel == Some(i) {
                style::selected()
            } else {
                blip_style(c.kind, c.activity.as_deref(), p.bearing, frame)
            };
            canvas.label(p, c.kind.glyph(), s);
        }
        canvas.lines()
    }
}

/// Exactly `rows` lines of at most `width` cells: the heading, then the
/// contacts scrolled to keep the selection in view.
fn panel(contacts: &[Contact], sel: Option<usize>, width: usize, rows: usize) -> Vec<Line<'static>> {
    let mut lines = vec![Line::styled("CONTACTS", style::heading())];
    if contacts.is_empty() {
        lines.push(Line::styled("no contacts", style::subtle()));
    }
    let idw = contacts.iter().map(|c| c.id.to_string().len()).max().unwrap_or(0);
    let progw = contacts.iter().map(|c| str_width(&c.progress)).max().unwrap_or(0);
    let waitw = if contacts.iter().any(|c| c.kind == Kind::Waiting) { 2 } else { 0 };
    let stepw = width.saturating_sub(2 + idw + 2 + 2 + progw + waitw);
    let shown = rows.saturating_sub(1).max(1);
    let offset = sel.map_or(0, |i| (i + 1).saturating_sub(shown));
    for (i, c) in contacts.iter().enumerate().skip(offset).take(shown) {
        let selected = sel == Some(i);
        let pick = |s: Style| if selected { style::selected() } else { s };
        let glyph = match c.kind {
            Kind::Running => style::active(),
            Kind::Waiting => style::accent().add_modifier(Modifier::BOLD),
        };
        let id = c.id.to_string();
        let mut spans = vec![
            Span::styled(c.kind.glyph(), pick(glyph)),
            Span::styled(format!(" {}{id}  ", " ".repeat(idw - id.len())), pick(style::fg())),
            Span::styled(format!("{}  ", routines::pad(&c.step, stepw)), pick(style::fg())),
            Span::styled(routines::pad(&c.progress, progw), pick(style::subtle())),
        ];
        if c.kind == Kind::Waiting {
            spans.push(Span::styled(" ⏸", pick(style::accent())));
        }
        let mut line = chrome::clip(Line::from(spans), width);
        if selected {
            let pad = width.saturating_sub(line.width());
            line.spans.push(Span::styled(" ".repeat(pad), style::selected()));
        }
        lines.push(line);
    }
    lines.truncate(rows);
    lines.resize(rows, Line::raw(""));
    lines.into_iter().map(|l| overlay::pad(l, width)).collect()
}

/// `作戦 Sakusen · radar` and the counts right-aligned, dropped whole when
/// they do not fit.
fn header(contacts: &[Contact], width: usize) -> Line<'static> {
    let running = contacts.iter().filter(|c| c.kind == Kind::Running).count();
    let waiting = contacts.len() - running;
    let name = chrome::capitalize(domain::instance::INSTANCE);
    let mut spans = vec![
        Span::raw("  "),
        Span::styled(style::APP_TITLE, style::accent().add_modifier(Modifier::BOLD)),
        Span::styled(format!(" {name} · radar"), style::subtle()),
    ];
    let right = format!("{running} running · {waiting} waiting");
    let used: usize = spans.iter().map(Span::width).sum();
    let rw = str_width(&right);
    if width == 0 {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(right, style::subtle()));
    } else if used + 1 + rw <= width {
        spans.push(Span::raw(" ".repeat(width - used - rw)));
        spans.push(Span::styled(right, style::subtle()));
    }
    chrome::clip(Line::from(spans), width)
}

#[cfg(test)]
mod tests;
