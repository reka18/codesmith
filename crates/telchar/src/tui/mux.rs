//! Drawing inside a terminal multiplexer that mishandles what Telchar
//! sends (D83 in DECISIONLOG.md).
//!
//! GNU screen (5.0 at least) drops a U+FE0E variation selector's cell
//! accounting, so the idle title's hammer shifts the rows after it, and with
//! its `truecolor` off (the default) it drops 24-bit colors entirely. Inside
//! screen the hammer is drawn without the selector and, unless
//! `tui.colors` says `truecolor`, every 24-bit color goes out as the nearest
//! xterm 256-color index. Both happen in one pass over the finished frame
//! ([`adapt`]), so no drawing code has to know.
//!
//! The same module works out the one-line fix shown at the top of a new
//! session ([`hint`]) when screen or tmux drops 24-bit color. Telchar never
//! edits those files itself. Everything here takes the environment, file
//! contents and tmux's answer as inputs, so tests never read the real ones.

use ratatui::buffer::Buffer;
use ratatui::style::Color;
use std::path::{Path, PathBuf};
use std::time::Duration;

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

/// The fix for a multiplexer that drops 24-bit color: a note and the
/// command that appends the setting to its config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    pub note: String,
    pub command: String,
}

/// What [`hint`] reads, all from outside so tests give their own.
pub struct Inputs<'a> {
    /// An environment variable.
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// A file's contents, `None` when it can't be read.
    pub read: &'a dyn Fn(&Path) -> Option<String>,
    /// Whether a file exists.
    pub exists: &'a dyn Fn(&Path) -> bool,
    /// tmux's `#{client_termfeatures}`, `None` when the command failed or
    /// timed out.
    pub tmux_features: &'a dyn Fn() -> Option<String>,
}

/// The fix to show at the top of a new session, if any: inside GNU screen
/// (`STY`) whose config has no `truecolor` line, or inside tmux (`TMUX`)
/// when the client isn't passing RGB. `tui.colors` set to anything but
/// `auto` is a choice already made, so it shows nothing.
pub fn hint(colors: Colors, i: &Inputs) -> Option<Hint> {
    if colors != Colors::Auto {
        return None;
    }
    let set = |k: &str| (i.env)(k).filter(|v| !v.is_empty());
    let home = set("HOME").map(PathBuf::from);
    if set("STY").is_some() {
        let (path, shown) = match set("SCREENRC") {
            Some(p) => (PathBuf::from(&p), shell_word(&p)),
            None => (home?.join(".screenrc"), "~/.screenrc".to_string()),
        };
        if (i.read)(&path).is_some_and(|t| has_truecolor(&t)) {
            return None;
        }
        return Some(Hint {
            note: "screen drops 24-bit color. Run this for screens started later \
                   (Ctrl-A :truecolor on for this one):"
                .into(),
            command: format!("echo 'truecolor on' >> {shown}"),
        });
    }
    if set("TMUX").is_some() {
        let features = (i.tmux_features)()?;
        let features = features.trim();
        // Empty: a tmux too old to say (before 3.2), so nothing is known.
        if features.is_empty() || features.split(',').any(|f| f.trim() == "RGB") {
            return None;
        }
        let home = home?;
        let xdg = set("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("tmux/tmux.conf");
        let dot = home.join(".tmux.conf");
        let path = if !(i.exists)(&dot) && (i.exists)(&xdg) {
            xdg
        } else {
            dot
        };
        let shown = match path.strip_prefix(&home) {
            Ok(rest) if is_plain(&rest.to_string_lossy()) => {
                format!("~/{}", rest.to_string_lossy())
            }
            _ => shell_word(&path.to_string_lossy()),
        };
        return Some(Hint {
            note: format!(
                "tmux drops 24-bit color. Run this, then tmux source-file {shown} (or start a new server):"
            ),
            command: format!("echo \"set -as terminal-features ',*:RGB'\" >> {shown}"),
        });
    }
    None
}

/// The hint as two rows at most `width` columns wide: the note, cut short
/// with `…` when it doesn't fit, then the command, whole when it fits
/// (indented by two when that fits too), else cut at the edge.
pub fn hint_rows(h: &Hint, width: usize) -> [String; 2] {
    use unicode_width::UnicodeWidthStr;
    let command = if h.command.width() + 2 <= width {
        format!("  {}", h.command)
    } else {
        clip(&h.command, width, "")
    };
    [clip(&h.note, width, "…"), command]
}

/// `s` cut to `width` columns, `tail` included when cut.
fn clip(s: &str, width: usize, tail: &str) -> String {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    if s.width() <= width {
        return s.to_string();
    }
    let room = width.saturating_sub(tail.width());
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > room {
            break;
        }
        used += w;
        out.push(c);
    }
    if width >= tail.width() {
        out.push_str(tail);
    }
    out
}

/// Whether a screen config has a `truecolor` line, on or off.
pub fn has_truecolor(text: &str) -> bool {
    text.lines()
        .any(|l| l.split_whitespace().next() == Some("truecolor"))
}

/// Characters a path can have and still be typed bare in a shell.
fn is_plain(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+,:@~".contains(c))
}

/// A path as one shell word: bare when plain, else single-quoted.
fn shell_word(s: &str) -> String {
    if is_plain(s) && !s.starts_with('~') {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// tmux's `#{client_termfeatures}`, asked with a short timeout; `None` when
/// tmux isn't there, fails or doesn't answer in time.
pub fn tmux_features(timeout: Duration) -> Option<String> {
    let mut cmd = std::process::Command::new("tmux");
    cmd.args(["display", "-p", "#{client_termfeatures}"]);
    output_within(&mut cmd, timeout)
}

/// A command's standard output, `None` when it can't start, fails or
/// takes longer than `timeout` (it's killed then).
fn output_within(cmd: &mut std::process::Command, timeout: Duration) -> Option<String> {
    use std::process::Stdio;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut out = String::new();
                std::io::Read::read_to_string(child.stdout.as_mut()?, &mut out).ok()?;
                return Some(out);
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// The hint for this process, from the real environment and files.
pub fn detect_hint(colors: Colors) -> Option<Hint> {
    hint(
        colors,
        &Inputs {
            env: &|k| std::env::var(k).ok(),
            read: &|p| std::fs::read_to_string(p).ok(),
            exists: &|p| p.exists(),
            tmux_features: &|| tmux_features(Duration::from_millis(300)),
        },
    )
}

#[cfg(test)]
#[path = "mux_tests.rs"]
mod tests;
