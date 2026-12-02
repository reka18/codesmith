//! The pairing QR code as an image, in terminals that can show one
//! (D78 in DECISIONLOG.md).
//!
//! Drawn with half blocks, the pairing link's QR code takes about 65
//! columns by 33 lines. A terminal that shows inline images gets a PNG
//! [`BOX_COLS`] cells wide (about [`BOX_ROWS`] high) instead, its modules
//! drawn at a whole number of pixels each so they stay sharp. Everywhere
//! else, and whenever it isn't sure, the dialog keeps the half blocks.
//!
//! Two protocols: iTerm2's inline images (iTerm2, WezTerm) and kitty's
//! graphics protocol (kitty, Ghostty). WezTerm reads both, but its kitty
//! support is off unless configured, so it gets iTerm2's. Inside tmux,
//! screen, zellij or an editor's terminal (Neovim, Vim, Emacs) neither is
//! passed through reliably, so the text stays.

use base64::Engine;

/// The image's box on screen, in cells. Cells are about twice as tall as
/// wide, so 24 by 12 is close to square; the terminal keeps the image's
/// aspect ratio inside it. With kitty's protocol only the width is sent,
/// and the rows it takes come from the cell size ([`Graphics::rows`]).
pub const BOX_COLS: usize = 24;
pub const BOX_ROWS: usize = 12;

/// The fewest and most rows the image is taken to cover, whatever cell
/// size the terminal reports.
pub const MIN_ROWS: usize = BOX_ROWS / 2;
pub const MAX_ROWS: usize = BOX_COLS;

/// Variables set inside a terminal that runs in another one (a
/// multiplexer or an editor's terminal), which passes images through
/// badly or not at all: any value means text.
const NESTED: &[&str] = &[
    "TMUX",
    "STY",
    "ZELLIJ",
    "NVIM",
    "INSIDE_EMACS",
    "VIM_TERMINAL",
];

/// The terminal's size, as `TIOCGWINSZ` reports it. Pixels are 0 when the
/// terminal doesn't say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
    pub xpixel: usize,
    pub ypixel: usize,
}

impl Size {
    /// A terminal `cols` wide that reports nothing else.
    pub fn cols(cols: usize) -> Size {
        Size {
            cols,
            rows: 0,
            xpixel: 0,
            ypixel: 0,
        }
    }
}

/// The quiet zone around the image's code, in modules (the standard's 4).
pub const QUIET: usize = 4;

/// About how many pixels wide the image is made. The terminal scales it to
/// the box; a whole number of pixels per module keeps the edges sharp.
const TARGET_PX: usize = 480;

/// The id the dialog's kitty image goes by, so it can be deleted again.
pub const KITTY_ID: u32 = 7247;

/// Base64 bytes per kitty chunk (the protocol's limit).
pub const KITTY_CHUNK: usize = 4096;

/// How the dialog can draw the QR code in this terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Graphics {
    /// Half blocks: every terminal.
    Text,
    /// iTerm2's inline images (OSC 1337).
    Iterm,
    /// kitty's graphics protocol (APC G).
    Kitty,
}

impl Graphics {
    /// What this process's terminal can show, from its environment.
    pub fn detect() -> Graphics {
        Graphics::from_env(|k| std::env::var(k).ok())
    }

    /// What a terminal with these environment variables can show. Text
    /// unless the variables clearly name a terminal with a protocol:
    ///
    /// - a terminal inside another (tmux, screen, zellij, or Neovim's, Vim's
    ///   or Emacs's terminal: `TMUX`, `STY`, `ZELLIJ`, `NVIM`,
    ///   `VIM_TERMINAL`, `INSIDE_EMACS` set to anything, or a `screen*` or
    ///   `tmux*` `TERM`), no `TERM` or a `dumb` one: text;
    /// - `TERM` set by kitty or Ghostty themselves (`xterm-kitty`,
    ///   `xterm-ghostty`): kitty's protocol;
    /// - `TERM_PROGRAM`, which each terminal sets for itself: `iTerm.app`
    ///   and `WezTerm` get iTerm2's, `ghostty` kitty's, and any other
    ///   (`Apple_Terminal`, an editor's terminal) text, even when another
    ///   terminal's variables leaked in from where it was started;
    /// - with no `TERM_PROGRAM`, `KITTY_WINDOW_ID`, `GHOSTTY_RESOURCES_DIR`
    ///   or `WEZTERM_PANE`/`WEZTERM_EXECUTABLE`, when only one of them is
    ///   there.
    ///
    /// The variable-based answers also need an `xterm*` `TERM` (each of
    /// these terminals' default), so a terminal of another kind started
    /// from one of them (it inherits their variables) gets text.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Graphics {
        let var = |k: &str| get(k).filter(|v| !v.is_empty());
        let term = var("TERM").unwrap_or_default();
        // Set at all, even empty: inside another terminal.
        if NESTED.iter().any(|k| get(k).is_some())
            || term.starts_with("screen")
            || term.starts_with("tmux")
        {
            return Graphics::Text;
        }
        match term.as_str() {
            "" | "dumb" => return Graphics::Text,
            "xterm-kitty" | "xterm-ghostty" => return Graphics::Kitty,
            _ => {}
        }
        let xterm = term.starts_with("xterm");
        if let Some(program) = var("TERM_PROGRAM") {
            return match program.as_str() {
                "iTerm.app" if xterm => Graphics::Iterm,
                "WezTerm" if xterm || term == "wezterm" => Graphics::Iterm,
                "ghostty" if xterm => Graphics::Kitty,
                _ => Graphics::Text,
            };
        }
        if !xterm {
            return Graphics::Text;
        }
        let kitty = var("KITTY_WINDOW_ID").is_some();
        let ghostty = var("GHOSTTY_RESOURCES_DIR").is_some();
        let wezterm = var("WEZTERM_PANE").is_some() || var("WEZTERM_EXECUTABLE").is_some();
        match (kitty, ghostty, wezterm) {
            (true, false, false) | (false, true, false) => Graphics::Kitty,
            (false, false, true) => Graphics::Iterm,
            // None, or more than one: not sure.
            _ => Graphics::Text,
        }
    }

    /// How many rows the image covers in a terminal of `size`, so the text
    /// can go under it. iTerm2 fits the image in its [`BOX_ROWS`] high
    /// box. kitty is sent only the width, keeping the square image square,
    /// so its height in rows is [`BOX_COLS`] cells' width over a cell's
    /// height, from the window's pixel size: [`BOX_ROWS`] when the
    /// terminal doesn't report pixels, and never outside
    /// [`MIN_ROWS`]..=[`MAX_ROWS`].
    pub fn rows(self, size: Size) -> usize {
        match self {
            Graphics::Kitty => kitty_rows(size),
            Graphics::Iterm | Graphics::Text => BOX_ROWS,
        }
    }

    /// Whether the code can be an image in a terminal `cols` wide.
    pub fn image_fits(self, cols: usize) -> bool {
        self != Graphics::Text && cols >= BOX_COLS
    }

    /// What takes this protocol's image off the screen before the screen
    /// is cleared or the dialog ends: kitty keeps images apart from the
    /// text, so they're deleted by id. iTerm2's image is part of the text
    /// and goes with it.
    pub fn delete(self) -> String {
        match self {
            Graphics::Kitty => format!("\x1b_Ga=d,d=I,i={KITTY_ID},q=2\x1b\\"),
            Graphics::Iterm | Graphics::Text => String::new(),
        }
    }

    /// The escape sequence that shows `png` [`BOX_COLS`] cells wide at the
    /// cursor (in a [`BOX_COLS`] by [`BOX_ROWS`] box with iTerm2's);
    /// empty for [`Graphics::Text`].
    pub fn show(self, png: &[u8]) -> String {
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        match self {
            Graphics::Text => String::new(),
            Graphics::Iterm => format!(
                "\x1b]1337;File=inline=1;size={};width={BOX_COLS};height={BOX_ROWS};preserveAspectRatio=1:{b64}\x07",
                png.len()
            ),
            Graphics::Kitty => {
                // Transmit and show a PNG, BOX_COLS cells wide (no rows,
                // so the terminal keeps it square), without moving the
                // cursor (C=1) and with no replies on any chunk (q=2: a
                // reply would arrive as typed keys).
                let mut out = String::new();
                let chunks: Vec<&str> = b64
                    .as_bytes()
                    .chunks(KITTY_CHUNK)
                    .map(|c| std::str::from_utf8(c).unwrap_or_default())
                    .collect();
                let last = chunks.len().saturating_sub(1);
                for (i, c) in chunks.iter().enumerate() {
                    let m = u8::from(i < last);
                    if i == 0 {
                        out.push_str(&format!(
                            "\x1b_Ga=T,f=100,t=d,i={KITTY_ID},c={BOX_COLS},C=1,q=2,m={m};{c}\x1b\\"
                        ));
                    } else {
                        out.push_str(&format!("\x1b_Gm={m},q=2;{c}\x1b\\"));
                    }
                }
                out
            }
        }
    }
}

/// The rows a square image [`BOX_COLS`] cells wide covers, from the
/// window's pixel size (see [`Graphics::rows`]).
pub fn kitty_rows(size: Size) -> usize {
    if size.cols == 0 || size.rows == 0 || size.xpixel == 0 || size.ypixel == 0 {
        return BOX_ROWS;
    }
    // BOX_COLS * (xpixel / cols) / (ypixel / rows), rounded up, in whole
    // numbers (u128: no overflow whatever the terminal reports).
    let num = (BOX_COLS * size.xpixel) as u128 * size.rows as u128;
    let den = size.cols as u128 * size.ypixel as u128;
    let rows = num.div_ceil(den).min(MAX_ROWS as u128) as usize;
    rows.clamp(MIN_ROWS, MAX_ROWS)
}

/// The QR code for `text` (error correction L, as the half blocks) as a
/// black-on-white PNG with a [`QUIET`] module quiet zone, each module a
/// square of a whole number of pixels. `None` when `text` is too long for a
/// QR code.
pub fn qr_png(text: &str) -> Option<Vec<u8>> {
    use image::{ImageEncoder, Luma};
    let (dark, modules) = modules(text)?;
    let scale = scale_for(modules);
    let px = (modules * scale) as u32;
    let img = image::GrayImage::from_fn(px, px, |x, y| {
        let (mx, my) = (x as usize / scale, y as usize / scale);
        Luma([if dark[my * modules + mx] { 0 } else { 255 }])
    });
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(img.as_raw(), px, px, image::ExtendedColorType::L8)
        .ok()?;
    Some(png)
}

/// Pixels per module for an image `modules` wide: a whole number, about
/// [`TARGET_PX`] in all, at least 1.
pub fn scale_for(modules: usize) -> usize {
    (TARGET_PX / modules).max(1)
}

/// Which modules of `text`'s code are dark, row by row, quiet zone
/// included, and the side in modules.
pub fn modules(text: &str) -> Option<(Vec<bool>, usize)> {
    use qrcode::{Color, EcLevel, QrCode};
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::L).ok()?;
    let w = code.width();
    let colors = code.to_colors();
    let size = w + 2 * QUIET;
    let mut dark = vec![false; size * size];
    for y in 0..w {
        for x in 0..w {
            dark[(y + QUIET) * size + x + QUIET] = colors[y * w + x] == Color::Dark;
        }
    }
    Some((dark, size))
}

#[cfg(test)]
#[path = "pair_image_tests.rs"]
mod tests;
