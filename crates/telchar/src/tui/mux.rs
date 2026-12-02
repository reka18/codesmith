//! Drawing inside a terminal multiplexer that mishandles what Telchar
//! sends (D83 in DECISIONLOG.md).
//!
//! GNU screen (5.0 at least) drops a U+FE0E variation selector's cell
//! accounting, so the idle title's hammer shifts the rows after it, and with
//! its `truecolor` off (the default) it drops 24-bit colors entirely. Inside
//! screen the hammer is drawn without the selector and, unless
//! `tui.colors` says `truecolor`, every 24-bit color goes out as the nearest
//! xterm 256-color index. Both happen in one pass over the finished frame
//! ([`adapt`]), so no drawing code has to know. The environment is read
//! once at startup and passed in, so tests never read the real one.
//!
//! The installers' fix for screen's and tmux's configs is
//! [`crate::color_fix`].

use ratatui::buffer::Buffer;
use ratatui::style::Color;

/// The text-presentation selector the hammer carries outside screen.
const VS15: char = '\u{FE0E}';

/// `tui.colors`: how colors go to the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Colors {
    /// 256 colors inside GNU screen, 24-bit elsewhere.
    #[default]
    Auto,
    /// Always 24-bit (screen with `truecolor on`).
    Truecolor,
    /// Always the nearest of the 256 xterm colors.
    Indexed,
}

impl Colors {
    /// The config's spelling: `auto`, `truecolor` or `256`.
    pub fn parse(s: &str) -> Option<Colors> {
        match s {
            "auto" => Some(Colors::Auto),
            "truecolor" => Some(Colors::Truecolor),
            "256" => Some(Colors::Indexed),
            _ => None,
        }
    }
}

/// Whether the UI runs inside GNU screen: `STY` is set, or `TERM` starts
/// with `screen` and `TMUX` is unset (tmux often uses `TERM=screen…` too).
pub fn inside_screen(get: impl Fn(&str) -> Option<String>) -> bool {
    let set = |k: &str| get(k).is_some_and(|v| !v.is_empty());
    if set("STY") {
        return true;
    }
    !set("TMUX") && get("TERM").is_some_and(|t| t.starts_with("screen"))
}

/// What the finished frame is adapted to, read once at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Output {
    /// Inside GNU screen: the hammer loses its selector.
    pub screen: bool,
    /// Every 24-bit color goes out as a 256-color index.
    pub indexed: bool,
}

impl Output {
    pub fn new(colors: Colors, screen: bool) -> Output {
        Output {
            screen,
            indexed: match colors {
                Colors::Auto => screen,
                Colors::Truecolor => false,
                Colors::Indexed => true,
            },
        }
    }
}

/// Adapt a drawn frame to [`Output`]: inside screen, no cell keeps a
/// U+FE0E selector; in 256-color mode, no cell keeps a 24-bit foreground,
/// background or underline color.
pub fn adapt(buf: &mut Buffer, out: Output) {
    if !out.screen && !out.indexed {
        return;
    }
    let mut cache = Cache::default();
    for cell in buf.content.iter_mut() {
        if out.screen && cell.symbol().contains(VS15) {
            let plain: String = cell.symbol().chars().filter(|c| *c != VS15).collect();
            cell.set_symbol(if plain.is_empty() { " " } else { &plain });
        }
        if out.indexed {
            cell.fg = cache.map(cell.fg);
            cell.bg = cache.map(cell.bg);
            cell.underline_color = cache.map(cell.underline_color);
        }
    }
}

/// The last few colors mapped in a frame: a frame has few distinct
/// colors, and the search is over 240 candidates.
#[derive(Default)]
struct Cache(Vec<((u8, u8, u8), u8)>);

impl Cache {
    fn map(&mut self, c: Color) -> Color {
        let Color::Rgb(r, g, b) = c else {
            return c;
        };
        if let Some((_, i)) = self.0.iter().find(|(k, _)| *k == (r, g, b)) {
            return Color::Indexed(*i);
        }
        let i = nearest_256(r, g, b);
        if self.0.len() >= 64 {
            self.0.remove(0);
        }
        self.0.push(((r, g, b), i));
        Color::Indexed(i)
    }
}

/// The 6x6x6 cube's levels.
const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// The RGB value of xterm color `i`, for `i` in 16..=255.
pub fn xterm_rgb(i: u8) -> (u8, u8, u8) {
    debug_assert!(i >= 16);
    if i >= 232 {
        let v = 8 + 10 * (i - 232);
        return (v, v, v);
    }
    let n = i - 16;
    (
        LEVELS[(n / 36) as usize],
        LEVELS[(n / 6 % 6) as usize],
        LEVELS[(n % 6) as usize],
    )
}

/// The "redmean" weighted distance (squared, scaled by 256): close to how
/// different two colors look, at a fraction of a perceptual model's cost.
fn distance((r1, g1, b1): (u8, u8, u8), (r2, g2, b2): (u8, u8, u8)) -> i64 {
    let rm = (r1 as i64 + r2 as i64) / 2;
    let dr = r1 as i64 - r2 as i64;
    let dg = g1 as i64 - g2 as i64;
    let db = b1 as i64 - b2 as i64;
    (512 + rm) * dr * dr + 1024 * dg * dg + (767 - rm) * db * db
}

/// The nearest xterm color to an RGB value, from the 6x6x6 cube and the
/// 24-step gray ramp (16..=255). 0..=15 are left out: themes remap them.
pub fn nearest_256(r: u8, g: u8, b: u8) -> u8 {
    let mut best = (i64::MAX, 16u8);
    for i in 16..=255u8 {
        let d = distance((r, g, b), xterm_rgb(i));
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1
}

#[cfg(test)]
#[path = "mux_tests.rs"]
mod tests;
