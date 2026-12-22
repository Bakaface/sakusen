//! Theme tokens and text styles; every colour in the TUI resolves through a
//! [`Token`]. The depth is fixed at startup from `NO_COLOR` and `COLORTERM`.
//! The background can change while the TUI is open, so a style must be
//! resolved when it is drawn, never stored.

use std::cell::Cell;

use ratatui::style::{Color, Modifier, Style};

/// The application title, 作戦.
pub(crate) const APP_TITLE: &str = "作戦";

/// Colour depth of the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Depth {
    TrueColor,
    Indexed,
    /// `NO_COLOR`: modifiers only.
    Mono,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Background {
    Dark,
    Light,
}

/// The relative luminance at which black and white text contrast equally
/// with the background.
const LUMINANCE_SPLIT: f64 = 0.179;

/// WCAG relative luminance of an sRGB colour, each channel from 0 to 1.
fn luminance(rgb: [f64; 3]) -> f64 {
    let [r, g, b] = rgb.map(|c| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

impl Background {
    /// Whether an sRGB colour, each channel from 0 to 1, is a light or a
    /// dark background.
    pub(crate) fn from_rgb(rgb: [f64; 3]) -> Self {
        if luminance(rgb) > LUMINANCE_SPLIT { Background::Light } else { Background::Dark }
    }

    /// The background `COLORFGBG` names in its last field: `7` or `9`–`15`
    /// is light, any other number dark; `None` when it names none.
    pub(crate) fn from_colorfgbg(value: Option<&str>) -> Option<Self> {
        let bg: u8 = value?.rsplit(';').next()?.trim().parse().ok()?;
        Some(if bg == 7 || (9..=15).contains(&bg) { Background::Light } else { Background::Dark })
    }

    /// The background to draw for: the forced one, else what the terminal
    /// reported, else what `COLORFGBG` names, else dark.
    pub(crate) fn choose(mode: config::ThemeMode, reported: Option<Self>, colorfgbg: Option<Self>) -> Self {
        match mode {
            config::ThemeMode::Dark => Background::Dark,
            config::ThemeMode::Light => Background::Light,
            config::ThemeMode::Auto => reported.or(colorfgbg).unwrap_or(Background::Dark),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Theme {
    pub(crate) depth: Depth,
    pub(crate) background: Background,
}

const DEFAULT: Theme = Theme { depth: Depth::TrueColor, background: Background::Dark };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Token {
    Fg,
    Strong,
    Muted,
    Subtle,
    Faint,
    /// A background token, like the diff tokens below.
    Select,
    Accent,
    /// Work in progress: a running task or step.
    Active,
    Success,
    Danger,
    /// Background of an added diff row.
    DiffAdd,
    /// Background of an added row's line-number gutters.
    DiffAddGutter,
    /// Background of a removed diff row.
    DiffRemove,
    /// Background of a removed row's line-number gutters.
    DiffRemoveGutter,
    /// Background of a hunk header row.
    DiffHunk,
}

impl Token {
    const fn is_background(self) -> bool {
        matches!(
            self,
            Token::Select
                | Token::DiffAdd
                | Token::DiffAddGutter
                | Token::DiffRemove
                | Token::DiffRemoveGutter
                | Token::DiffHunk
        )
    }
}

/// One token's values: truecolor dark and light, xterm-256 dark and
/// light, then the modifiers it carries at every depth and alone in mono.
struct Entry {
    tc: Option<(u32, u32)>,
    indexed: Option<(u8, u8)>,
    modifier: Modifier,
    mono: Modifier,
}

const fn entry(token: Token) -> Entry {
    const NONE: Modifier = Modifier::empty();
    let (tc, indexed, modifier, mono) = match token {
        Token::Fg => (None, None, NONE, NONE),
        Token::Strong => {
            (Some((0xF2F2F2, 0x111111)), Some((255, 233)), Modifier::BOLD, Modifier::BOLD)
        }
        Token::Muted => (Some((0xA8A8A8, 0x5C5C5C)), Some((248, 240)), NONE, NONE),
        Token::Subtle => (Some((0x7A7A7A, 0x737373)), Some((244, 243)), NONE, Modifier::DIM),
        Token::Faint => (Some((0x3D3D3D, 0xD4D4D4)), Some((237, 252)), NONE, Modifier::DIM),
        Token::Select => (Some((0x262626, 0xEEEEEE)), Some((235, 255)), NONE, Modifier::REVERSED),
        Token::Accent => (Some((0xE6C06E, 0x8A6400)), Some((179, 94)), NONE, Modifier::BOLD),
        Token::Active => (Some((0x86CFCB, 0x1F7A74)), Some((116, 23)), NONE, NONE),
        Token::Success => (Some((0xA8CC8C, 0x4D7F2A)), Some((150, 28)), NONE, NONE),
        Token::Danger => (Some((0xE26D6D, 0xB83232)), Some((167, 124)), NONE, Modifier::BOLD),
        // Diff rows carry their kind in the `+`/`-` marker too, so mono needs
        // no modifier.
        Token::DiffAdd => (Some((0x1B2F22, 0xE6FFEC)), Some((22, 194)), NONE, NONE),
        Token::DiffAddGutter => (Some((0x24472E, 0xCCFFD8)), Some((28, 157)), NONE, NONE),
        Token::DiffRemove => (Some((0x3A1E21, 0xFFEBE9)), Some((52, 224)), NONE, NONE),
        Token::DiffRemoveGutter => (Some((0x5C2A2D, 0xFFD7D5)), Some((88, 217)), NONE, NONE),
        Token::DiffHunk => (Some((0x1C2B3F, 0xDDF4FF)), Some((17, 195)), NONE, NONE),
    };
    Entry { tc, indexed, modifier, mono }
}

const fn rgb(hex: u32) -> Color {
    Color::Rgb(((hex >> 16) & 0xFF) as u8, ((hex >> 8) & 0xFF) as u8, (hex & 0xFF) as u8)
}

impl Depth {
    /// `NO_COLOR` set and non-empty wins; `COLORTERM` `truecolor`/`24bit`
    /// picks 24-bit colour, anything else xterm-256.
    pub(crate) fn detect(no_color: Option<&str>, colorterm: Option<&str>) -> Self {
        if no_color.is_some_and(|v| !v.is_empty()) {
            Depth::Mono
        } else if colorterm
            .map(|v| v.trim().to_ascii_lowercase())
            .is_some_and(|v| v == "truecolor" || v == "24bit")
        {
            Depth::TrueColor
        } else {
            Depth::Indexed
        }
    }
}

impl Theme {
    pub(crate) fn style(self, token: Token) -> Style {
        let e = entry(token);
        let light = self.background == Background::Light;
        let colour = match self.depth {
            Depth::Mono => return Style::new().add_modifier(e.mono),
            Depth::TrueColor => e.tc.map(|(dark, lt)| rgb(if light { lt } else { dark })),
            Depth::Indexed => e.indexed.map(|(dark, lt)| Color::Indexed(if light { lt } else { dark })),
        };
        let s = Style::new().add_modifier(e.modifier);
        match colour {
            None => s,
            Some(c) if token.is_background() => s.bg(c),
            Some(c) => s.fg(c),
        }
    }
}

thread_local! {
    /// The render loop is one thread and owns the theme.
    static THEME: Cell<Theme> = const { Cell::new(DEFAULT) };
}

pub(crate) fn set(theme: Theme) {
    THEME.set(theme);
}

/// Switches the palette, keeping the depth; the next draw shows it.
pub(crate) fn set_background(background: Background) {
    THEME.set(Theme { background, ..theme() });
}

fn theme() -> Theme {
    THEME.get()
}

fn token(t: Token) -> Style {
    theme().style(t)
}

pub(crate) fn fg() -> Style {
    token(Token::Fg)
}

pub(crate) fn strong() -> Style {
    token(Token::Strong)
}

pub(crate) fn muted() -> Style {
    token(Token::Muted)
}

pub(crate) fn subtle() -> Style {
    token(Token::Subtle)
}

pub(crate) fn faint() -> Style {
    token(Token::Faint)
}

pub(crate) fn select() -> Style {
    token(Token::Select)
}

pub(crate) fn accent() -> Style {
    token(Token::Accent)
}

/// The 作戦 logo gold.
pub(crate) fn logo() -> Style {
    accent().add_modifier(Modifier::BOLD)
}

pub(crate) fn active() -> Style {
    token(Token::Active)
}

pub(crate) fn success() -> Style {
    token(Token::Success)
}

pub(crate) fn danger() -> Style {
    token(Token::Danger)
}

pub(crate) fn diff_add() -> Style {
    token(Token::DiffAdd)
}

pub(crate) fn diff_add_gutter() -> Style {
    token(Token::DiffAddGutter)
}

pub(crate) fn diff_remove() -> Style {
    token(Token::DiffRemove)
}

pub(crate) fn diff_remove_gutter() -> Style {
    token(Token::DiffRemoveGutter)
}

pub(crate) fn diff_hunk() -> Style {
    token(Token::DiffHunk)
}

/// The selected row: strong text on the select background.
pub(crate) fn selected() -> Style {
    strong().patch(select())
}

/// A row selected in visual mode: accent text on the select background,
/// not bold, so it differs from the cursor row at every depth.
pub(crate) fn visual() -> Style {
    accent().patch(select()).remove_modifier(Modifier::BOLD)
}

/// A search-matched row.
pub(crate) fn search_match() -> Style {
    Style::new().add_modifier(Modifier::UNDERLINED)
}

pub(crate) fn normal() -> Style {
    fg()
}

pub(crate) fn dim() -> Style {
    subtle()
}

/// The column header text; its bottom border is drawn in [`faint`].
pub(crate) fn header() -> Style {
    subtle()
}

pub(crate) fn heading() -> Style {
    strong()
}

/// Style of a status; an unknown status uses the normal text.
pub(crate) fn state(status: &str) -> Style {
    match status {
        "pending" => subtle(),
        "init" => subtle().add_modifier(Modifier::ITALIC),
        "running" => active(),
        "awaiting-approval" => accent().add_modifier(Modifier::BOLD),
        "awaiting-children" | "finalizing" | "summarizing" | "summarizing_step" => muted(),
        "tmux" => fg().add_modifier(Modifier::BOLD),
        "merge-blocked" | "resolving-conflicts" => accent(),
        "completed" => success(),
        "failed" => danger(),
        "merge-failed" => danger().add_modifier(Modifier::BOLD),
        _ => normal(),
    }
}

/// Style of a priority.
pub(crate) fn priority(priority: &str) -> Style {
    priority_fn(priority)()
}

/// [`priority`], for a caller that stores it until it draws.
pub(crate) fn priority_fn(priority: &str) -> fn() -> Style {
    match priority {
        "low" => subtle,
        "high" => strong,
        "urgent" => || danger().add_modifier(Modifier::BOLD),
        _ => normal,
    }
}

/// The priority badge glyph; medium (the default) has none.
pub(crate) fn priority_badge(priority: &str) -> &'static str {
    match priority {
        "urgent" => "‼",
        "high" => "↑",
        "low" => "↓",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_depth() {
        assert_eq!(Depth::detect(Some("1"), Some("truecolor")), Depth::Mono);
        assert_eq!(Depth::detect(Some(""), Some("truecolor")), Depth::TrueColor);
        assert_eq!(Depth::detect(None, Some("truecolor")), Depth::TrueColor);
        assert_eq!(Depth::detect(None, Some(" 24BIT ")), Depth::TrueColor);
        assert_eq!(Depth::detect(None, None), Depth::Indexed);
        assert_eq!(Depth::detect(None, Some("256color")), Depth::Indexed);
    }

    const DARK: Option<Background> = Some(Background::Dark);
    const LIGHT: Option<Background> = Some(Background::Light);

    #[test]
    fn reads_the_background_from_colorfgbg() {
        for (value, want) in [
            (None, None),
            (Some(""), None),
            (Some("garbage"), None),
            (Some("0;default"), None),
            (Some("15;0"), DARK),
            (Some("0;8"), DARK),
            (Some("0;7"), LIGHT),
            (Some("0;15"), LIGHT),
            (Some("0;default;15"), LIGHT),
        ] {
            assert_eq!(Background::from_colorfgbg(value), want, "{value:?}");
        }
    }

    #[test]
    fn chooses_override_then_report_then_colorfgbg_then_dark() {
        use config::ThemeMode;
        for reported in [None, DARK, LIGHT] {
            for colorfgbg in [None, DARK, LIGHT] {
                let choose = |mode| Background::choose(mode, reported, colorfgbg);
                assert_eq!(choose(ThemeMode::Dark), Background::Dark);
                assert_eq!(choose(ThemeMode::Light), Background::Light);
                let want = match (reported, colorfgbg) {
                    (Some(b), _) | (None, Some(b)) => b,
                    (None, None) => Background::Dark,
                };
                assert_eq!(choose(ThemeMode::Auto), want, "{reported:?} {colorfgbg:?}");
            }
        }
    }

    fn channels(hex: u32) -> [f64; 3] {
        [hex >> 16, hex >> 8, hex].map(|c| f64::from(c & 0xFF) / 255.0)
    }

    #[test]
    fn luminance_picks_the_background() {
        for (hex, want) in [
            (0x000000, Background::Dark),
            (0x1A1A1A, Background::Dark),
            (0x002B36, Background::Dark),
            // Either side of the split.
            (0x6E6E6E, Background::Dark),
            (0x808080, Background::Light),
            // The channels do not weigh the same.
            (0x0000FF, Background::Dark),
            (0x00FF00, Background::Light),
            (0xFFFFF8, Background::Light),
            (0xFFFFFF, Background::Light),
        ] {
            assert_eq!(Background::from_rgb(channels(hex)), want, "{hex:06X}");
        }
    }

    #[test]
    fn set_background_changes_the_styles_and_keeps_the_depth() {
        set(Theme { depth: Depth::Indexed, background: Background::Dark });
        assert_eq!(accent().fg, Some(Color::Indexed(179)));
        set_background(Background::Light);
        assert_eq!(accent().fg, Some(Color::Indexed(94)));
        set_background(Background::Dark);
        assert_eq!(accent().fg, Some(Color::Indexed(179)));
    }

    /// WCAG contrast of a token's text on a typical background of its theme.
    fn contrast(theme: Theme, token: Token) -> f64 {
        let text = match theme.style(token).fg {
            Some(Color::Rgb(r, g, b)) => [r, g, b],
            Some(Color::Indexed(n)) => indexed_rgb(n).into(),
            other => panic!("{token:?} has no text colour: {other:?}"),
        };
        let page = if theme.background == Background::Dark { 0x0A0A0A } else { 0xFFFFF8 };
        let (a, b) = (luminance(text.map(|c| f64::from(c) / 255.0)), luminance(channels(page)));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_tokens_are_readable() {
        for theme in ALL.into_iter().filter(|t| t.depth != Depth::Mono) {
            for t in [
                Token::Strong,
                Token::Muted,
                Token::Subtle,
                Token::Accent,
                Token::Active,
                Token::Success,
                Token::Danger,
            ] {
                let ratio = contrast(theme, t);
                assert!(ratio >= 4.5, "{t:?} in {theme:?}: {ratio:.2}");
            }
            assert!(contrast(theme, Token::Subtle) < contrast(theme, Token::Muted), "{theme:?}");
        }
    }

    const TOKENS: [Token; 15] = [
        Token::Fg,
        Token::Strong,
        Token::Muted,
        Token::Subtle,
        Token::Faint,
        Token::Select,
        Token::Accent,
        Token::Active,
        Token::Success,
        Token::Danger,
        Token::DiffAdd,
        Token::DiffAddGutter,
        Token::DiffRemove,
        Token::DiffRemoveGutter,
        Token::DiffHunk,
    ];

    const ALL: [Theme; 5] = [
        Theme { depth: Depth::TrueColor, background: Background::Dark },
        Theme { depth: Depth::TrueColor, background: Background::Light },
        Theme { depth: Depth::Indexed, background: Background::Dark },
        Theme { depth: Depth::Indexed, background: Background::Light },
        Theme { depth: Depth::Mono, background: Background::Dark },
    ];

    #[test]
    fn resolves_tokens() {
        let [tc_dark, tc_light, idx_dark, idx_light, mono] = ALL;
        assert_eq!(tc_dark.style(Token::Accent).fg, Some(Color::Rgb(0xE6, 0xC0, 0x6E)));
        assert_eq!(tc_light.style(Token::Accent).fg, Some(Color::Rgb(0x8A, 0x64, 0x00)));
        assert_eq!(idx_light.style(Token::Accent).fg, Some(Color::Indexed(94)));
        assert_eq!(mono.style(Token::Accent), Style::new().add_modifier(Modifier::BOLD));
        assert_eq!(mono.style(Token::Select), Style::new().add_modifier(Modifier::REVERSED));
        assert_eq!(idx_dark.style(Token::Success).fg, Some(Color::Indexed(150)));
        assert_eq!(idx_light.style(Token::Success).fg, Some(Color::Indexed(28)));
        assert_eq!(tc_dark.style(Token::Select).bg, Some(Color::Rgb(0x26, 0x26, 0x26)));
        assert_eq!(tc_dark.style(Token::Select).fg, None);
        assert_eq!(idx_dark.style(Token::Select).bg, Some(Color::Indexed(235)));
        let strong = tc_dark.style(Token::Strong);
        assert_eq!(strong.fg, Some(Color::Rgb(0xF2, 0xF2, 0xF2)));
        assert!(strong.add_modifier.contains(Modifier::BOLD));
        assert_eq!(tc_dark.style(Token::Fg), Style::new());
        for theme in ALL {
            for t in TOKENS {
                let s = theme.style(t);
                assert_eq!(s.bg.is_some(), t.is_background() && theme.depth != Depth::Mono, "{t:?}");
                if theme.depth == Depth::Mono {
                    assert!(s.fg.is_none() && s.bg.is_none(), "{t:?}");
                }
            }
        }
    }

    #[test]
    fn visual_rows_differ_from_the_cursor_row() {
        for theme in ALL {
            let selected = theme.style(Token::Strong).patch(theme.style(Token::Select));
            let visual =
                theme.style(Token::Accent).patch(theme.style(Token::Select)).remove_modifier(Modifier::BOLD);
            assert_ne!(visual, selected, "{theme:?}");
        }
    }

    #[test]
    fn resolves_every_token_in_every_theme() {
        let [tc_dark, tc_light, idx_dark, idx_light, mono] = ALL;
        let none = Modifier::empty();
        let fg = |c: Color, m: Modifier| Style::new().fg(c).add_modifier(m);
        let rgb3 = |r, g, b| Color::Rgb(r, g, b);
        let ix = Color::Indexed;
        let bold = Modifier::BOLD;
        let dim = Modifier::DIM;
        // Token, truecolor dark, truecolor light, 256 dark, 256 light, mono.
        let bg = |c: Color| Style::new().bg(c);
        let table: [(Token, Style, Style, Style, Style, Style); 15] = [
            (Token::Fg, Style::new(), Style::new(), Style::new(), Style::new(), Style::new()),
            (
                Token::Strong,
                fg(rgb3(0xF2, 0xF2, 0xF2), bold),
                fg(rgb3(0x11, 0x11, 0x11), bold),
                fg(ix(255), bold),
                fg(ix(233), bold),
                Style::new().add_modifier(bold),
            ),
            (
                Token::Muted,
                fg(rgb3(0xA8, 0xA8, 0xA8), none),
                fg(rgb3(0x5C, 0x5C, 0x5C), none),
                fg(ix(248), none),
                fg(ix(240), none),
                Style::new(),
            ),
            (
                Token::Subtle,
                fg(rgb3(0x7A, 0x7A, 0x7A), none),
                fg(rgb3(0x73, 0x73, 0x73), none),
                fg(ix(244), none),
                fg(ix(243), none),
                Style::new().add_modifier(dim),
            ),
            (
                Token::Faint,
                fg(rgb3(0x3D, 0x3D, 0x3D), none),
                fg(rgb3(0xD4, 0xD4, 0xD4), none),
                fg(ix(237), none),
                fg(ix(252), none),
                Style::new().add_modifier(dim),
            ),
            (
                Token::Select,
                Style::new().bg(rgb3(0x26, 0x26, 0x26)),
                Style::new().bg(rgb3(0xEE, 0xEE, 0xEE)),
                Style::new().bg(ix(235)),
                Style::new().bg(ix(255)),
                Style::new().add_modifier(Modifier::REVERSED),
            ),
            (
                Token::Accent,
                fg(rgb3(0xE6, 0xC0, 0x6E), none),
                fg(rgb3(0x8A, 0x64, 0x00), none),
                fg(ix(179), none),
                fg(ix(94), none),
                Style::new().add_modifier(bold),
            ),
            (
                Token::Active,
                fg(rgb3(0x86, 0xCF, 0xCB), none),
                fg(rgb3(0x1F, 0x7A, 0x74), none),
                fg(ix(116), none),
                fg(ix(23), none),
                Style::new(),
            ),
            (
                Token::Success,
                fg(rgb3(0xA8, 0xCC, 0x8C), none),
                fg(rgb3(0x4D, 0x7F, 0x2A), none),
                fg(ix(150), none),
                fg(ix(28), none),
                Style::new(),
            ),
            (
                Token::Danger,
                fg(rgb3(0xE2, 0x6D, 0x6D), none),
                fg(rgb3(0xB8, 0x32, 0x32), none),
                fg(ix(167), none),
                fg(ix(124), none),
                Style::new().add_modifier(bold),
            ),
            (
                Token::DiffAdd,
                bg(rgb3(0x1B, 0x2F, 0x22)),
                bg(rgb3(0xE6, 0xFF, 0xEC)),
                bg(ix(22)),
                bg(ix(194)),
                Style::new(),
            ),
            (
                Token::DiffAddGutter,
                bg(rgb3(0x24, 0x47, 0x2E)),
                bg(rgb3(0xCC, 0xFF, 0xD8)),
                bg(ix(28)),
                bg(ix(157)),
                Style::new(),
            ),
            (
                Token::DiffRemove,
                bg(rgb3(0x3A, 0x1E, 0x21)),
                bg(rgb3(0xFF, 0xEB, 0xE9)),
                bg(ix(52)),
                bg(ix(224)),
                Style::new(),
            ),
            (
                Token::DiffRemoveGutter,
                bg(rgb3(0x5C, 0x2A, 0x2D)),
                bg(rgb3(0xFF, 0xD7, 0xD5)),
                bg(ix(88)),
                bg(ix(217)),
                Style::new(),
            ),
            (
                Token::DiffHunk,
                bg(rgb3(0x1C, 0x2B, 0x3F)),
                bg(rgb3(0xDD, 0xF4, 0xFF)),
                bg(ix(17)),
                bg(ix(195)),
                Style::new(),
            ),
        ];
        for (t, a, b, c, d, e) in table {
            assert_eq!(tc_dark.style(t), a, "{t:?} truecolor dark");
            assert_eq!(tc_light.style(t), b, "{t:?} truecolor light");
            assert_eq!(idx_dark.style(t), c, "{t:?} 256 dark");
            assert_eq!(idx_light.style(t), d, "{t:?} 256 light");
            assert_eq!(mono.style(t), e, "{t:?} mono");
        }
        let mono_light = Theme { depth: Depth::Mono, background: Background::Light };
        for t in TOKENS {
            assert_eq!(mono_light.style(t), mono.style(t), "{t:?}");
        }
    }

    #[test]
    fn status_and_priority_styles() {
        let italic = Modifier::ITALIC;
        let bold = Modifier::BOLD;
        for (status, want) in [
            ("pending", subtle()),
            ("init", subtle().add_modifier(italic)),
            ("running", active()),
            ("awaiting-approval", accent().add_modifier(bold)),
            ("awaiting-children", muted()),
            ("finalizing", muted()),
            ("summarizing", muted()),
            ("summarizing_step", muted()),
            ("tmux", fg().add_modifier(bold)),
            ("merge-blocked", accent()),
            ("resolving-conflicts", accent()),
            ("completed", success()),
            ("failed", danger()),
            ("merge-failed", danger().add_modifier(bold)),
            ("unknown", fg()),
        ] {
            assert_eq!(state(status), want, "{status}");
        }
        for (p, want) in [
            ("low", subtle()),
            ("medium", fg()),
            ("high", strong()),
            ("urgent", danger().add_modifier(bold)),
            ("other", fg()),
        ] {
            assert_eq!(priority(p), want, "{p}");
        }
        assert_eq!(selected(), strong().patch(select()));
        assert_eq!(search_match(), Style::new().add_modifier(Modifier::UNDERLINED));
    }

    /// The xterm-256 palette entry as RGB (cube and grey ramp only).
    fn indexed_rgb(n: u8) -> (u8, u8, u8) {
        let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
        match n {
            16..=231 => {
                let i = n - 16;
                (level(i / 36), level((i / 6) % 6), level(i % 6))
            }
            232..=255 => {
                let g = 8 + 10 * (n - 232);
                (g, g, g)
            }
            _ => panic!("system colour {n} in the palette"),
        }
    }

    #[test]
    fn no_token_but_the_hunk_row_is_blue() {
        for theme in ALL {
            for t in TOKENS.into_iter().filter(|&t| t != Token::DiffHunk) {
                let s = theme.style(t);
                for c in [s.fg, s.bg].into_iter().flatten() {
                    let (r, g, b) = match c {
                        Color::Rgb(r, g, b) => (r, g, b),
                        Color::Indexed(n) => indexed_rgb(n),
                        other => panic!("unexpected colour {other:?}"),
                    };
                    assert!(
                        !(i16::from(b) > i16::from(r) + 8 && i16::from(b) > i16::from(g) + 8),
                        "{t:?} in {theme:?} is blue: {c:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn diff_gutters_are_stronger_than_their_rows() {
        let luma = |c: Color| match c {
            Color::Rgb(r, g, b) => u32::from(r) + u32::from(g) + u32::from(b),
            Color::Indexed(n) => {
                let (r, g, b) = indexed_rgb(n);
                u32::from(r) + u32::from(g) + u32::from(b)
            }
            other => panic!("unexpected colour {other:?}"),
        };
        for theme in ALL.into_iter().filter(|t| t.depth != Depth::Mono) {
            for (row, gutter) in [(Token::DiffAdd, Token::DiffAddGutter), (Token::DiffRemove, Token::DiffRemoveGutter)] {
                let (r, g) = (luma(theme.style(row).bg.unwrap()), luma(theme.style(gutter).bg.unwrap()));
                // Stronger means further from the terminal's own background.
                let stronger = if theme.background == Background::Dark { g > r } else { g < r };
                assert!(stronger, "{row:?} in {theme:?}");
            }
        }
    }

    #[test]
    fn medium_has_no_badge() {
        assert_eq!(priority_badge("medium"), "");
        assert_eq!(priority_badge("low"), "↓");
        assert_eq!(priority_badge("high"), "↑");
        assert_eq!(priority_badge("urgent"), "‼");
    }
}
