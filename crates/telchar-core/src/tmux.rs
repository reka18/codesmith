//! Telchar's own tmux (D92), which hosts background sessions: found beside
//! the running Telchar, never the user's tmux and never on `PATH`.
//!
//! A release ships it in its tarball at `libexec/telchar/tmux`, and every
//! install puts it in the same place relative to the binary:
//! `~/.local/libexec/telchar/tmux` beside `~/.local/bin/telchar`
//! (`install.sh`, `telchar upgrade`), `libexec/telchar/tmux` in Homebrew's
//! keg, `/usr/libexec/telchar/tmux` for the apt package. It came in the
//! same tarball as the binary, which the install checked (`SHA256SUMS`,
//! minisign), so here it's only checked to be Telchar's own file: a regular
//! file, executable, owned by this user or root, and writable by nobody
//! else.
//!
//! `TELCHAR_TMUX` names another tmux instead (development and tests),
//! with the same ownership checks.

use std::path::{Path, PathBuf};

/// The variable that names another tmux.
pub const VAR: &str = "TELCHAR_TMUX";

/// Where an install puts Telchar's tmux, for the binary at `exe`.
pub fn installed_path(exe: &Path) -> Option<PathBuf> {
    let bin = exe.parent()?;
    Some(bin.parent()?.join("libexec").join("telchar").join("tmux"))
}

/// Telchar's tmux, or why there's none.
pub fn locate() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os(VAR).filter(|v| !v.is_empty()) {
        let p = PathBuf::from(p);
        trusted(&p).map_err(|e| format!("{VAR} ({}): {e}", p.display()))?;
        return Ok(p);
    }
    let exe = std::env::current_exe()
        .and_then(|e| e.canonicalize())
        .map_err(|e| format!("can't find this Telchar: {e}"))?;
    let path =
        installed_path(&exe).ok_or_else(|| "can't find this Telchar's folder".to_string())?;
    if !path.exists() {
        return Err(format!(
            "background sessions need Telchar's own tmux, which a release install puts at {}. This Telchar doesn't have it (built from source?): install a release, or set {VAR} to a tmux to use",
            path.display()
        ));
    }
    trusted(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Whether `p` may be run as Telchar's tmux: a regular file (symlinks
/// followed), executable, owned by this user or root, and not writable by
/// its group or others.
pub fn trusted(p: &Path) -> Result<(), String> {
    let m = std::fs::metadata(p).map_err(|e| e.to_string())?;
    if !m.is_file() {
        return Err("not a file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let me = crate::daemon::fs::euid();
        if m.uid() != me && m.uid() != 0 {
            return Err("owned by another user".into());
        }
        if m.mode() & 0o022 != 0 {
            return Err("writable by others".into());
        }
        if m.mode() & 0o100 == 0 {
            return Err("not executable".into());
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "tmux_tests.rs"]
mod tests;
