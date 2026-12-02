//! The lines every installer prints after its banner when GNU screen or
//! tmux is installed but not set up for 24-bit color (D83): a short note
//! and one command to copy that appends the setting to its config file.
//! Telchar never edits those files itself.
//!
//! It goes by what's installed and configured, not by running inside a
//! multiplexer, since an installer usually isn't. `telchar upgrade` prints
//! it after its banner; install.sh and the Homebrew formula run the hidden
//! `telchar color-fix` for it. Everything here takes the environment and
//! the files as inputs, so tests never read the real ones.

use std::path::{Path, PathBuf};

/// One multiplexer's fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    pub note: String,
    pub command: String,
}

/// What [`fixes`] reads, all from outside so tests give their own.
pub struct Inputs<'a> {
    /// An environment variable.
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// A file's contents, `None` when it can't be read (or isn't there).
    pub read: &'a dyn Fn(&Path) -> Option<String>,
    /// Whether a path is an executable file.
    pub executable: &'a dyn Fn(&Path) -> bool,
}

/// The fixes for this machine: screen's when `screen` is on `PATH` and
/// its config (`$SCREENRC`, else `~/.screenrc`) has no `truecolor` line,
/// on or off; tmux's when `tmux` is on `PATH` and its config has no
/// `terminal-features` or `terminal-overrides` line granting `RGB` or
/// `Tc`.
pub fn fixes(i: &Inputs) -> Vec<Fix> {
    let set = |k: &str| (i.env)(k).filter(|v| !v.is_empty());
    let home = set("HOME").map(PathBuf::from);
    let path = set("PATH").unwrap_or_default();
    let mut out = Vec::new();
    if on_path(&path, "screen", i.executable) {
        let file = match set("SCREENRC") {
            Some(p) => Some((PathBuf::from(&p), shell_word(&p))),
            None => home
                .as_ref()
                .map(|h| (h.join(".screenrc"), "~/.screenrc".to_string())),
        };
        if let Some((file, shown)) = file {
            if !(i.read)(&file).is_some_and(|t| screen_has_truecolor(&t)) {
                out.push(Fix {
                    note: "GNU screen: for 24-bit color in new screens \
                           (Ctrl-A :truecolor on for a running one), run:"
                        .into(),
                    command: format!("echo 'truecolor on' >> {shown}"),
                });
            }
        }
    }
    if let (true, Some(home)) = (on_path(&path, "tmux", i.executable), &home) {
        let xdg = set("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("tmux/tmux.conf");
        let dot = home.join(".tmux.conf");
        let (dot_text, xdg_text) = ((i.read)(&dot), (i.read)(&xdg));
        let (file, text) = match (dot_text, xdg_text) {
            (None, Some(t)) => (xdg, Some(t)),
            (d, _) => (dot, d),
        };
        if !text.is_some_and(|t| tmux_grants_rgb(&t)) {
            let shown = match file.strip_prefix(home) {
                Ok(rest) if is_plain(&rest.to_string_lossy()) => {
                    format!("~/{}", rest.to_string_lossy())
                }
                _ => shell_word(&file.to_string_lossy()),
            };
            out.push(Fix {
                note: format!(
                    "tmux: for 24-bit color, run this, then tmux source-file {shown} \
                     (or start a new server):"
                ),
                command: format!("echo \"set -as terminal-features ',*:RGB'\" >> {shown}"),
            });
        }
    }
    out
}

/// The fixes as printed: each note, then its command indented by two,
/// with a blank line before them; nothing when there are none.
pub fn text(fixes: &[Fix]) -> String {
    let mut out = String::new();
    for f in fixes {
        out.push_str(&format!("\n{}\n  {}\n", f.note, f.command));
    }
    out
}

/// The text for this process, from the real environment and files.
pub fn detect() -> String {
    text(&fixes(&Inputs {
        env: &|k| std::env::var(k).ok(),
        read: &|p| std::fs::read_to_string(p).ok(),
        executable: &is_executable,
    }))
}

/// Whether `name` is an executable file in one of `path`'s folders.
fn on_path(path: &str, name: &str, executable: &dyn Fn(&Path) -> bool) -> bool {
    path.split(':')
        .filter(|d| !d.is_empty())
        .any(|d| executable(&Path::new(d).join(name)))
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// Whether a screen config has a `truecolor` line, on or off.
pub fn screen_has_truecolor(text: &str) -> bool {
    text.lines()
        .any(|l| l.split_whitespace().next() == Some("truecolor"))
}

/// Whether a tmux config has a line (not a comment) setting
/// `terminal-features` or `terminal-overrides` that grants `RGB` or `Tc`.
pub fn tmux_grants_rgb(text: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim_start();
        if l.starts_with('#') {
            return false;
        }
        let Some(at) = ["terminal-features", "terminal-overrides"]
            .iter()
            .filter_map(|k| l.find(k).map(|i| i + k.len()))
            .min()
        else {
            return false;
        };
        l[at..]
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == "RGB" || w == "Tc")
    })
}

/// Characters a path can have and still be typed bare in a shell.
fn is_plain(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+,:@".contains(c))
}

/// A path as one shell word: bare when plain, else single-quoted.
fn shell_word(s: &str) -> String {
    if is_plain(s) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
#[path = "color_fix_tests.rs"]
mod tests;
