//! The pairing QR code as an image, in terminals that can show one
//! (D78 in DECISIONLOG.md).
//!
//! Drawn with half blocks, the pairing link's QR code takes about 65
//! columns by 33 lines. A terminal that shows inline images gets a PNG in a
//! fixed box of [`BOX_COLS`] by [`BOX_ROWS`] cells instead, its modules
//! drawn at a whole number of pixels each so they stay sharp. Everywhere
//! else, and whenever it isn't sure, the dialog keeps the half blocks.
//!
//! Two protocols: iTerm2's inline images (iTerm2, WezTerm) and kitty's
//! graphics protocol (kitty, Ghostty). WezTerm reads both, but its kitty
//! support is off unless configured, so it gets iTerm2's. Inside tmux or
//! screen neither is passed through reliably, so the text stays.

use base64::Engine;

/// The image's box on screen, in cells. Cells are about twice as tall as
/// wide, so 24 by 12 is close to square; the terminal keeps the image's
/// aspect ratio inside it.
pub const BOX_COLS: usize = 24;
pub const BOX_ROWS: usize = 12;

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
    /// - a multiplexer (`TMUX`, `STY`, a `screen*` or `tmux*` `TERM`), no
    ///   `TERM` or a `dumb` one: text;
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
        if var("TMUX").is_some()
            || var("STY").is_some()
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

    /// The escape sequence that shows `png` in a [`BOX_COLS`] by
    /// [`BOX_ROWS`] box at the cursor; empty for [`Graphics::Text`].
    pub fn show(self, png: &[u8]) -> String {
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        match self {
            Graphics::Text => String::new(),
            Graphics::Iterm => format!(
                "\x1b]1337;File=inline=1;size={};width={BOX_COLS};height={BOX_ROWS};preserveAspectRatio=1:{b64}\x07",
                png.len()
            ),
            Graphics::Kitty => {
                // Transmit and show a PNG, sized in cells, without moving
                // the cursor (C=1) and with no replies (q=2: a reply would
                // arrive as typed keys).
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
                            "\x1b_Ga=T,f=100,t=d,i={KITTY_ID},c={BOX_COLS},r={BOX_ROWS},C=1,q=2,m={m};{c}\x1b\\"
                        ));
                    } else {
                        out.push_str(&format!("\x1b_Gm={m};{c}\x1b\\"));
                    }
                }
                out
            }
        }
    }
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
