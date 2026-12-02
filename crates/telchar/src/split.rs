//! Two Telchars installed (D85): the one running and another `telchar` on
//! `PATH` that's a different file with a different version or build. The
//! TUI says so once as it starts, `telchar --version` says so on stderr,
//! and `telchar upgrade` says when `PATH` runs a copy other than the one
//! it replaced.
//!
//! Nothing runs when every `telchar` on `PATH` is this very file. Another
//! copy is asked for its `--version`, with [`NO_CHECK_VAR`] set so it
//! doesn't look in turn, and given [`PROBE_TIMEOUT`] to answer.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Set (to anything) to skip the check: in a copy asked for its version,
/// and in tests.
pub const NO_CHECK_VAR: &str = "TELCHAR_NO_SPLIT_CHECK";

/// How long another copy has to answer `--version`.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// The program's name on `PATH`.
const NAME: &str = "telchar";

/// This build's version as `--version` shows it after `telchar `: the
/// version, then the build id in brackets when there is one
/// (`0.8.0 (1a2b3c4d5e6f)`), so builds of one version differ.
pub fn version() -> &'static str {
    static V: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    V.get_or_init(|| with_build(env!("CARGO_PKG_VERSION"), env!("TELCHAR_BUILD_ID")))
}

fn with_build(version: &str, build: &str) -> String {
    if build.is_empty() {
        version.to_string()
    } else {
        format!("{version} ({build})")
    }
}

/// A copy of Telchar: where it is, and its version as `--version` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub path: PathBuf,
    pub version: String,
}

/// Every `telchar` on `path` (a `PATH` value), in order: executable files
/// only, symlinks resolved, without repeats.
pub fn on_path(path: &OsStr) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() || !dir.is_absolute() {
            continue;
        }
        let p = dir.join(NAME);
        if !is_executable(&p) {
            continue;
        }
        let p = p.canonicalize().unwrap_or(p);
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

/// What `p --version` says after `telchar `, if it answers in time.
pub fn version_of(p: &Path) -> Option<String> {
    use std::io::Read;
    let mut child = std::process::Command::new(p)
        .arg("--version")
        .env(NO_CHECK_VAR, "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    let line = out.lines().next()?.trim();
    let v = line.strip_prefix("telchar ")?.trim();
    (!v.is_empty()).then(|| v.chars().take(80).collect())
}

/// The notice for `current` and the `others` on `PATH`, `first` being the
/// one `PATH` runs: `None` when every other copy is the same version and
/// build.
pub fn notice(current: &Copy, others: &[Copy], first: Option<&Path>) -> Option<String> {
    let differ: Vec<&Copy> = others
        .iter()
        .filter(|o| o.path != current.path && o.version != current.version)
        .collect();
    if differ.is_empty() {
        return None;
    }
    let list = differ
        .iter()
        .map(|o| format!("{} ({})", o.path.display(), o.version))
        .collect::<Vec<_>>()
        .join(", ");
    let runs = match first {
        Some(f) if f == current.path => "this one".to_string(),
        Some(f) => f.display().to_string(),
        None => "neither".to_string(),
    };
    Some(format!(
        "Telchar is installed twice: this is {} ({}), and PATH also has {list}. `telchar` runs {runs}; remove the one you don't use.",
        current.path.display(),
        current.version
    ))
}

/// Check the copy at `exe` against every `telchar` on `path`. Runs another
/// copy only when there's one that's a different file.
pub fn check(exe: &Path, path: &OsStr) -> Option<String> {
    let exe = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let all = on_path(path);
    let others: Vec<Copy> = all
        .iter()
        .filter(|p| **p != exe)
        .filter_map(|p| {
            Some(Copy {
                path: p.clone(),
                version: version_of(p)?,
            })
        })
        .collect();
    if others.is_empty() {
        return None;
    }
    let me = Copy {
        path: exe,
        version: version().to_string(),
    };
    notice(&me, &others, all.first().map(PathBuf::as_path))
}

/// [`check`] for the running program and `$PATH`, unless
/// [`NO_CHECK_VAR`] is set.
pub fn check_here() -> Option<String> {
    if std::env::var_os(NO_CHECK_VAR).is_some() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    check(&exe, &std::env::var_os("PATH")?)
}

/// After `telchar upgrade` replaced `exe`: a note when `PATH` runs another
/// file, so the upgrade wouldn't show.
pub fn path_runs_other(exe: &Path, path: &OsStr) -> Option<String> {
    let exe = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let first = on_path(path).into_iter().next()?;
    (first != exe).then(|| {
        format!(
            "Note: this upgraded {}, but `telchar` on your PATH runs {}, which wasn't changed. Remove one, or put {} first on your PATH.",
            exe.display(),
            first.display(),
            exe.parent().unwrap_or(Path::new("/")).display()
        )
    })
}

#[cfg(test)]
#[path = "split_tests.rs"]
mod tests;
