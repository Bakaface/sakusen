//! The sortie: planes fly left to right over the composer after a new task
//! is created from it, one per top-level step of the chosen workflow.

use ratatui::text::{Line, Span};

use crate::style;

/// Frames the sortie lasts; about 1.5 s at the animation frame rate.
pub(crate) const FRAMES: usize = 19;
const MAX_PLANES: usize = 12;
/// Small planes following a fan-out step's plane.
const SQUADRON: usize = 3;
/// The composer's input glyph column.
const START_COL: usize = 3;
/// The first plane's sky row; the sky starts under the header, so this is
/// the composer's first input row.
const FIRST_ROW: usize = 2;
/// Cells a lead's trail takes, which must leave the screen too.
const TRAIL: usize = 6;
const MIN_WIDTH: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Plane {
    /// A step's plane.
    Lead,
    /// A squadron plane after a fan-out step.
    Small,
}

impl Plane {
    fn glyph(self) -> &'static str {
        match self {
            Plane::Lead => "✈",
            Plane::Small => "›",
        }
    }

    /// Solid and fading trail cells.
    fn trail(self) -> (usize, usize) {
        match self {
            Plane::Lead => (3, 3),
            Plane::Small => (1, 2),
        }
    }

    fn start(self) -> usize {
        match self {
            Plane::Lead => START_COL,
            Plane::Small => START_COL + 2,
        }
    }
}

/// The planes for workflow `w`; a missing definition flies one plane.
pub(crate) fn formation(w: Option<&config::Workflow>) -> Vec<Plane> {
    let mut planes = Vec::new();
    for step in w.map(|w| w.steps.as_slice()).unwrap_or_default() {
        planes.push(Plane::Lead);
        if step.kind == config::StepKind::Fanout {
            planes.extend([Plane::Small; SQUADRON]);
        }
    }
    if planes.is_empty() {
        planes.push(Plane::Lead);
    }
    planes.truncate(MAX_PLANES);
    planes
}

/// The sky rows of the planes that fit in `sky_rows`, in order. A squadron
/// tucks under its lead; every lead has a blank row above it.
fn rows(planes: &[Plane], sky_rows: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut row = FIRST_ROW;
    for (i, p) in planes.iter().enumerate() {
        if i > 0 {
            row += if *p == Plane::Small { 1 } else { 2 };
        }
        if row >= sky_rows {
            break;
        }
        out.push(row);
    }
    out
}

#[derive(Debug, Clone)]
pub(crate) struct Sortie {
    planes: Vec<Plane>,
    frame: usize,
}

impl Sortie {
    /// `None` when the screen has no room for a plane.
    pub(crate) fn launch(planes: Vec<Plane>, width: usize, sky_rows: usize) -> Option<Sortie> {
        if width < MIN_WIDTH || rows(&planes, sky_rows).is_empty() {
            return None;
        }
        Some(Sortie { planes, frame: 0 })
    }

    pub(crate) fn advance(&mut self) {
        self.frame += 1;
    }

    pub(crate) fn done(&self) -> bool {
        self.frame >= FRAMES
    }

    /// Column of plane `i`: every plane shows from the first frame, plane `i`
    /// starts moving at frame `i`, and the last one with its trail leaves the
    /// screen as the sortie ends, so no blank frame shows.
    fn column(&self, i: usize, plane: Plane, width: usize) -> usize {
        let start = plane.start();
        let span = FRAMES.saturating_sub(self.planes.len() - 1).max(1);
        let moved = self.frame.saturating_sub(i);
        start + (width + TRAIL).saturating_sub(start) * moved / span
    }

    /// Exactly `sky_rows` lines, none wider than `width`; `None` when the
    /// screen has shrunk below room for a plane.
    pub(crate) fn render(&self, width: usize, sky_rows: usize) -> Option<Vec<Line<'static>>> {
        let rows = rows(&self.planes, sky_rows);
        if width < MIN_WIDTH || rows.is_empty() {
            return None;
        }
        let mut lines = vec![Line::raw(""); sky_rows];
        for (i, (&plane, row)) in self.planes.iter().zip(rows).enumerate() {
            if let Some(line) = lines.get_mut(row) {
                *line = plane_line(plane, self.column(i, plane, width), width);
            }
        }
        Some(lines)
    }
}

/// Plane glyph at column `x` with its trail behind, cut at `width`.
fn plane_line(plane: Plane, x: usize, width: usize) -> Line<'static> {
    let (solid, fade) = plane.trail();
    let solid_from = x.saturating_sub(solid);
    let fade_from = solid_from.saturating_sub(fade);
    if fade_from >= width {
        return Line::raw("");
    }
    let clip = |n: usize| n.min(width);
    let mut spans = vec![
        Span::raw(" ".repeat(fade_from)),
        Span::styled("·".repeat(clip(solid_from) - fade_from), style::faint()),
        Span::styled("─".repeat(clip(x) - clip(solid_from)), style::subtle()),
    ];
    if x < width {
        spans.push(Span::styled(plane.glyph(), style::accent()));
    }
    spans.retain(|s| !s.content.is_empty());
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::{Step, StepKind, Workflow};

    fn workflow(kinds: &[StepKind]) -> Workflow {
        let mut w = Workflow::builtin();
        w.steps = kinds.iter().map(|k| Step { kind: *k, ..Step::pseudo("x") }).collect();
        w
    }

    fn leads(n: usize) -> Vec<Plane> {
        vec![Plane::Lead; n]
    }

    /// Display column of `glyph` on `line`, if drawn.
    fn col_of(line: &Line<'_>, glyph: &str) -> Option<usize> {
        let mut col = 0;
        for s in &line.spans {
            if s.content == glyph {
                return Some(col);
            }
            col += s.width();
        }
        None
    }

    fn glyphs(lines: &[Line<'_>]) -> usize {
        lines.iter().flat_map(|l| &l.spans).filter(|s| s.content == "✈" || s.content == "›").count()
    }

    #[test]
    fn one_plane_per_step() {
        use Plane::{Lead, Small};
        assert_eq!(formation(Some(&workflow(&[StepKind::Agent; 4]))), leads(4));
        assert_eq!(formation(None), leads(1));
        assert_eq!(formation(Some(&workflow(&[]))), leads(1));
        assert_eq!(
            formation(Some(&workflow(&[StepKind::Agent, StepKind::Fanout, StepKind::Agent]))),
            vec![Lead, Lead, Small, Small, Small, Lead]
        );
    }

    #[test]
    fn formation_caps_at_the_maximum() {
        assert_eq!(formation(Some(&workflow(&[StepKind::Agent; 15]))), leads(MAX_PLANES));
        assert_eq!(formation(Some(&workflow(&[StepKind::Fanout; 5]))).len(), MAX_PLANES);
    }

    #[test]
    fn small_screens_fly_fewer_planes_or_none() {
        assert!(Sortie::launch(leads(1), MIN_WIDTH - 1, 24).is_none());
        assert!(Sortie::launch(leads(1), 80, FIRST_ROW).is_none());
        let s = Sortie::launch(leads(4), 80, 5).unwrap();
        let lines = s.render(80, 5).unwrap();
        assert_eq!(glyphs(&lines), 2);
        assert!(col_of(&lines[2], "✈").is_some() && col_of(&lines[4], "✈").is_some());
    }

    #[test]
    fn squadron_tucks_under_its_lead() {
        let planes = formation(Some(&workflow(&[StepKind::Fanout, StepKind::Agent])));
        let lines = Sortie::launch(planes, 80, 24).unwrap().render(80, 24).unwrap();
        assert_eq!(col_of(&lines[2], "✈"), Some(START_COL));
        for line in &lines[3..6] {
            assert_eq!(col_of(line, "›"), Some(START_COL + 2));
        }
        assert_eq!(col_of(&lines[7], "✈"), Some(START_COL));
    }

    /// Flies `planes` at `w`×`h`: every plane sits at its start column until
    /// its turn, never moves back, and all are gone with their trails once
    /// the sortie is done.
    fn fly(planes: Vec<Plane>, w: usize, h: usize) {
        let rows = rows(&planes, h);
        let mut s = Sortie::launch(planes.clone(), w, h).unwrap();
        let mut last: Vec<usize> = planes.iter().map(|p| p.start()).collect();
        for frame in 0..FRAMES {
            assert!(!s.done());
            let lines = s.render(w, h).unwrap();
            for (i, (&row, prev)) in rows.iter().zip(last.iter_mut()).enumerate() {
                let col = col_of(&lines[row], planes[i].glyph()).unwrap_or(w);
                if frame <= i {
                    assert_eq!(col, planes[i].start(), "plane {i} frame {frame}");
                }
                assert!(col >= *prev, "plane {i} moved back at frame {frame}");
                *prev = col;
            }
            s.advance();
        }
        assert!(s.done());
        let lines = s.render(w, h).unwrap();
        assert!(lines.iter().all(|l| l.width() == 0), "{lines:?}");
    }

    #[test]
    fn planes_launch_staggered_and_leave_as_the_sortie_ends() {
        fly(leads(4), 60, 24);
        let full = formation(Some(&workflow(&[StepKind::Fanout, StepKind::Agent, StepKind::Fanout, StepKind::Agent, StepKind::Fanout])));
        assert_eq!(full.len(), MAX_PLANES);
        fly(full, 120, 40);
    }

    #[test]
    fn a_shrunk_screen_draws_no_sortie() {
        let s = Sortie::launch(leads(2), 80, 24).unwrap();
        assert!(s.render(80, FIRST_ROW).is_none());
        assert!(s.render(MIN_WIDTH - 1, 24).is_none());
    }

    #[test]
    fn lines_fit_the_width_through_resizes() {
        let planes = formation(Some(&workflow(&[StepKind::Fanout, StepKind::Agent, StepKind::Agent])));
        let mut s = Sortie::launch(planes, 10, 24).unwrap();
        for frame in 0..FRAMES {
            let (w, h) = if frame % 2 == 0 { (10, 24) } else { (33, 6) };
            let lines = s.render(w, h).unwrap();
            assert_eq!(lines.len(), h);
            assert!(lines.iter().all(|l| l.width() <= w), "frame {frame}: {lines:?}");
            s.advance();
        }
    }

    #[test]
    fn planes_take_the_input_colour_and_trails_are_grey() {
        let mut s = Sortie::launch(leads(1), 40, 4).unwrap();
        for _ in 0..3 {
            s.advance();
        }
        let line = &s.render(40, 4).unwrap()[FIRST_ROW];
        let style_of = |c: &str| line.spans.iter().find(|s| s.content.contains(c)).map(|s| s.style);
        assert_eq!(style_of("✈"), Some(style::accent()));
        assert_eq!(style_of("─"), Some(style::subtle()));
        assert_eq!(style_of("·"), Some(style::faint()));
    }
}
