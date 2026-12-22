//! Rendering: the header crumbs, prompt box, chips, advanced fields, preview pane and hints.

use super::line::cursor_spans;
use super::{CHIP_GAP, Chip, Field, Focus, Form, INDENT, INPUT_PLACEHOLDER, Mode, PROMPT, Picker, TWO_PANE, UNSET};
use crate::chrome::{self, Hint, hint};
use crate::graph;
use crate::overlay::{self, Anchor};
use crate::style;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

impl Form {
    // --- rendering ---

    /// The header crumbs.
    pub(crate) fn crumbs(&self) -> Vec<String> {
        let title = |t: &str| if t.is_empty() { String::new() } else { format!(" {t}") };
        match &self.mode {
            Mode::New => vec!["new task".to_owned()],
            Mode::Blocking { id, title: t } => vec!["new task".to_owned(), format!("blocks #{id}{}", title(t))],
            Mode::Continue { id, title: t } if t.is_empty() => vec![format!("continue #{id}")],
            Mode::Continue { id, title: t } => vec![format!("continue #{id} · {t}")],
            Mode::Routine(name) => vec![format!("run routine · {name}")],
        }
    }

    fn hints(&self) -> &'static [Hint] {
        match self.mode {
            Mode::Routine(_) => ROUTINE_HINTS,
            Mode::Continue { .. } => CONTINUE_HINTS,
            Mode::New | Mode::Blocking { .. } => HINTS,
        }
    }

    /// The prompt box `width` columns wide, at most `max_rows` text rows,
    /// with a one-column margin on each side.
    fn prompt_box(&self, width: usize, max_rows: usize) -> Vec<Line<'static>> {
        let inner = width.saturating_sub(6).max(4);
        let text_w = inner.saturating_sub(Line::raw(PROMPT).width() + 1).max(1);
        let focused = self.focus == Focus::Prompt && self.popover.is_none();
        let glyph = |first: bool| Span::styled(if first { PROMPT } else { "  " }, style::accent());
        let mut content = Vec::new();
        if self.input.is_empty() {
            let (first, rest) = INPUT_PLACEHOLDER.split_at(1);
            let first_style = if focused { Style::new().add_modifier(Modifier::REVERSED) } else { style::subtle() };
            content.push(Line::from(vec![
                glyph(true),
                Span::styled(first, first_style),
                Span::styled(rest, style::subtle()),
            ]));
        } else {
            let (rows, cursor_row) = self.input.rows(text_w);
            let shown = rows.len().min(max_rows.max(1));
            let start = (cursor_row + 1).saturating_sub(shown);
            let (_, ccol) = self.input.cursor();
            let text_style = if self.pins.input { style::subtle() } else { style::fg() };
            for (i, &(line, from, to)) in rows.iter().enumerate().skip(start).take(shown) {
                let chars = self.input.line(line);
                let part = chars.get(from..to).unwrap_or_default();
                let mut spans = vec![glyph(from == 0)];
                if focused && !self.pins.input && i == cursor_row {
                    spans.extend(cursor_spans(part, ccol.saturating_sub(from), text_style));
                } else {
                    spans.push(Span::styled(part.iter().collect::<String>(), text_style));
                }
                content.push(Line::from(spans));
            }
        }
        let title = if self.pins.input { "input · pinned by workflow" } else { "" };
        let border = if focused { style::accent() } else { style::subtle() };
        let boxed = overlay::boxed(title, content, inner, border);
        boxed
            .into_iter()
            .map(|l| {
                let mut spans = vec![Span::raw(" ")];
                spans.extend(l.spans);
                Line::from(spans)
            })
            .collect()
    }

    /// The chip row wrapped to `width`, and each chip's (line, column).
    fn chip_rows(&self, width: usize) -> (Vec<Line<'static>>, Vec<(usize, usize)>) {
        let mut lines: Vec<Vec<Span<'static>>> = Vec::new();
        let mut at = Vec::new();
        let mut cur: Vec<Span<'static>> = vec![Span::raw(INDENT)];
        let mut cur_w = INDENT.len();
        for (i, chip) in self.chips().into_iter().enumerate() {
            let focused = self.focus == Focus::Chips && self.chip == i && self.popover.is_none();
            let value = self.chip_value(chip);
            let mut spans = if self.locked(chip) {
                vec![Span::styled(format!("{} {value} · pinned", chip.name()), style::subtle())]
            } else if chip == Chip::Advanced {
                vec![Span::styled(format!("{} {value}", chip.name()), style::subtle())]
            } else {
                vec![
                    Span::styled(chip.name(), style::subtle()),
                    Span::styled(" ▸ ", style::faint()),
                    Span::styled(value, style::fg()),
                ]
            };
            if focused {
                spans = spans.into_iter().map(|s| Span::styled(s.content, s.style.patch(style::selected()))).collect();
            }
            let w: usize = spans.iter().map(Span::width).sum();
            if cur_w > INDENT.len() && cur_w + CHIP_GAP.len() + w > width {
                lines.push(std::mem::replace(&mut cur, vec![Span::raw(INDENT)]));
                cur_w = INDENT.len();
            }
            if cur_w > INDENT.len() {
                cur.push(Span::raw(CHIP_GAP));
                cur_w += CHIP_GAP.len();
            }
            at.push((lines.len(), cur_w));
            cur.extend(spans);
            cur_w += w;
        }
        if cur_w > INDENT.len() {
            lines.push(cur);
        }
        (lines.into_iter().map(|s| chrome::fit(Line::from(s), width)).collect(), at)
    }

    /// The advanced section: a rule, then one row per shown field.
    fn advanced_rows(&self, width: usize) -> (Vec<Line<'static>>, Vec<Field>) {
        let mut rule = Line::from(vec![
            Span::styled(format!("{INDENT}── "), style::faint()),
            Span::styled("advanced", style::subtle()),
        ]);
        let fill = width.saturating_sub(rule.width() + 2);
        rule.push_span(Span::styled(format!(" {}", "─".repeat(fill)), style::faint()));
        let mut lines = vec![rule];
        let mut order = Vec::new();
        for field in self.shown_fields() {
            let focused = self.focus == Focus::Advanced(field) && self.popover.is_none();
            let label_style = if focused { style::accent().add_modifier(Modifier::BOLD) } else { style::subtle() };
            let mut spans = vec![Span::raw(INDENT), Span::styled(format!("{:<10}", field.name()), label_style)];
            let room = width.saturating_sub(INDENT.len() + 10 + 1);
            let input = match field {
                Field::Title => &self.title,
                Field::Slug => &self.slug,
                Field::Workdir => &self.workdir,
                Field::Branch => &self.branch,
                Field::Checkout => &self.checkout,
            };
            if self.field_pinned(field) {
                spans.push(Span::styled(format!("{} · pinned", input.value()), style::subtle()));
            } else if field == Field::Checkout {
                let v = input.value();
                let shown = if v.is_empty() { UNSET.to_owned() } else { v };
                let style = if focused { style::selected() } else { style::fg() };
                spans.push(Span::styled(shown, style));
                spans.push(Span::styled("  enter to pick", style::subtle()));
            } else {
                spans.extend(input.spans(room, focused));
            }
            lines.push(chrome::fit(Line::from(spans), width));
            order.push(field);
        }
        (lines, order)
    }

    /// The error lines under the chips, in `danger`.
    fn error_rows(&self, width: usize) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        if self.branch_conflict() {
            out.push(chrome::fit(Line::styled(format!("{INDENT}✗ branch equals target"), style::danger()), width));
        }
        if !self.error.is_empty() {
            out.push(chrome::fit(Line::styled(format!("{INDENT}✗ {}", self.error), style::danger()), width));
        }
        out
    }

    fn image_rows(&self, width: usize) -> Vec<Line<'static>> {
        if self.images.is_empty() {
            return Vec::new();
        }
        let mut out = vec![Line::from(vec![Span::raw(INDENT), Span::styled("Attached images:", style::heading())])];
        for img in &self.images {
            let name =
                std::path::Path::new(img).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            out.push(chrome::fit(
                Line::from(vec![
                    Span::raw(INDENT),
                    Span::styled(format!("  ■ {name}"), style::muted()),
                    Span::styled(format!(" ({img})"), style::subtle()),
                ]),
                width,
            ));
        }
        out
    }

    /// The wide preview pane: the workflow, its graph and its pins.
    fn preview_pane(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        let mut out = vec![chrome::fit(Line::styled(self.workflow.clone(), style::strong()), width)];
        let Some(w) = self.workflow_def() else { return out };
        for l in crate::wrap::wrap(&w.description, width) {
            if !l.is_empty() {
                out.push(chrome::fit(Line::styled(l, style::subtle()), width));
            }
        }
        out.push(Line::raw(""));
        let pins = pin_rows(&w.pins);
        let room = height.saturating_sub(out.len() + pins.len() + 2);
        let full = graph::render(w, None, width, graph::Mode::Full);
        let graph = if height == 0 || full.len() <= room { full } else { graph::render(w, None, width, graph::Mode::Compact) };
        out.extend(graph);
        if !pins.is_empty() {
            out.push(Line::raw(""));
            out.push(Line::styled("pins", style::subtle()));
            out.extend(pins.into_iter().map(|l| chrome::fit(l, width)));
        }
        out
    }

    /// The composer under `header`, `height` rows tall with the footer on
    /// the last row (0: unbounded).
    pub(crate) fn render(&self, header: Line<'static>, width: usize, height: usize) -> Vec<Line<'static>> {
        let routine = matches!(self.mode, Mode::Routine(_));
        let wide = width >= TWO_PANE && !routine;
        let left_w = if wide { width * 60 / 100 } else { width };
        let (chips, chip_at) = self.chip_rows(left_w);
        let (advanced, fields) = if self.advanced { self.advanced_rows(left_w) } else { (Vec::new(), Vec::new()) };
        let errors = self.error_rows(left_w);
        let images = self.image_rows(left_w);
        let mini = match (wide, self.workflow_def()) {
            (false, Some(w)) if !routine => graph::render(w, None, left_w.saturating_sub(INDENT.len()), graph::Mode::Mini),
            _ => Vec::new(),
        };
        let fixed = 2 + 2 + images.len() + chips.len() + advanced.len() + errors.len() + 2 + mini.len() * 2;
        let max_rows = if height == 0 { usize::MAX } else { height.saturating_sub(fixed).max(1) };
        let mut body = self.prompt_box(left_w, max_rows);
        let prompt_end = body.len();
        body.extend(images);
        body.extend(chips);
        let chips_end = body.len();
        let advanced_start = body.len();
        body.extend(advanced);
        body.extend(errors);
        if !mini.is_empty() {
            body.push(Line::raw(""));
            body.extend(mini.into_iter().map(|l| {
                let mut spans = vec![Span::raw(INDENT)];
                spans.extend(l.spans);
                Line::from(spans)
            }));
        }
        if wide {
            let right_w = width - left_w - 2;
            let pane = self.preview_pane(right_w, height.saturating_sub(4));
            let n = body.len().max(pane.len());
            body.resize(n, Line::raw(""));
            for (line, right) in body.iter_mut().zip(pane) {
                let mut spans = overlay::pad(std::mem::take(line), left_w + 2).spans;
                spans.extend(right.spans);
                *line = chrome::clip(Line::from(spans), width);
            }
        }
        let mut lines = vec![header, Line::raw("")];
        let top = lines.len();
        lines.extend(body);
        let footer = chrome::footer(self.hints(), width);
        if height > 0 {
            lines.truncate(height.saturating_sub(1));
            lines.resize(height.saturating_sub(1), Line::raw(""));
        } else {
            lines.push(Line::raw(""));
        }
        lines.push(footer);
        let Some(pop) = &self.popover else { return lines };
        let (row, col, dim) = match pop.picker {
            Picker::Commands(..) => (top + prompt_end, INDENT.len(), false),
            Picker::Checkout => {
                let i = fields.iter().position(|f| *f == Field::Checkout).map_or(0, |i| i + 2);
                (top + advanced_start + i, INDENT.len() + 10, true)
            }
            Picker::Chip(_) => {
                let c = chip_at.get(self.chip).map_or(INDENT.len(), |&(_, c)| c);
                (top + chips_end, c, true)
            }
        };
        let screen_h = if height == 0 { lines.len() } else { height };
        let room = screen_h.saturating_sub(row).max(10.min(screen_h));
        let boxed = pop.sel.popover(width, room);
        let base = if dim { overlay::dim(lines) } else { lines };
        overlay::splice(base, &boxed, Anchor::At { row, col }, width, screen_h)
    }
}

/// A workflow's pins as `name value` rows.
fn pin_rows(p: &config::Pins) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let mut push = |name: &str, value: String| {
        out.push(Line::from(vec![Span::styled(format!("  {name:<9}"), style::subtle()), Span::styled(value, style::fg())]));
    };
    if !p.input.is_empty() {
        push("input", p.input.lines().next().unwrap_or_default().to_owned());
    }
    if let Some(w) = p.worktree {
        push("worktree", if w { "on" } else { "off" }.to_owned());
    }
    for (name, value) in [("branch", &p.branch), ("checkout", &p.checkout), ("target", &p.target), ("workdir", &p.workdir)] {
        if !value.is_empty() {
            push(name, value.clone());
        }
    }
    out
}

const HINTS: &[Hint] = &[
    hint("enter", "create", 0),
    hint("ctrl+j", "newline", 1),
    hint("tab", "options", 0),
    hint("/", "commands", 2),
    hint("ctrl+g", "editor", 3),
    hint("ctrl+h", "help", 0),
];

const CONTINUE_HINTS: &[Hint] = &[
    hint("enter", "continue", 0),
    hint("ctrl+j", "newline", 1),
    hint("tab", "options", 0),
    hint("ctrl+g", "editor", 3),
    hint("ctrl+h", "help", 0),
];

const ROUTINE_HINTS: &[Hint] = &[hint("enter", "run", 0), hint("ctrl+j", "new line", 0), hint("esc", "cancel", 0)];
