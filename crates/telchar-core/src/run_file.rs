//! The files `telchar run -f PATH` puts in its message ([D77]), taken as
//! OpenCode's `run -f` takes them: a file that's missing, a folder, a FIFO
//! or other special file, or larger than [`MAX_BYTES`] stops the run,
//! naming the file and why. A symlink is followed.
//!
//! One thing OpenCode doesn't have: Telchar's secret-file guards cover
//! attached files too, so `-f` naming a guarded file, or a symlink to one,
//! stops the run as well ([`guard`]).
//!
//! Each file is opened once ([`take`]), and everything is judged and read
//! through that handle: its type and size from the handle, the guard on
//! the path's names once the path is seen to still lead to the opened
//! file, and the bytes from the handle. Nothing opens the path again, so
//! a path switched to something else while it's checked (a symlink
//! flipped to a key or a FIFO) is refused or never read.
//!
//! [D77]: ../../../DECISIONLOG.md#d77

use std::io::Read;
use std::path::{Path, PathBuf};

/// The largest file `-f` takes: the limit on media a prompt or `read`
/// takes in ([`crate::media::MAX_INGEST_BYTES`], OpenCode's
/// `MAX_ATTACHMENT_BYTES`), for text too.
pub const MAX_BYTES: u64 = crate::media::MAX_INGEST_BYTES;

/// Why a guarded secret file can't be attached.
pub const GUARDED: &str = "it's a secret file Telchar guards, and attaching it doesn't lift the guard (a configured allow rule naming the file does)";

/// Why a file that turned into another one while it was taken is refused.
pub const CHANGED: &str = "it changed while it was being checked";

/// A file taken for the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// As given.
    pub given: PathBuf,
    /// Its contents, read through the handle that was checked.
    pub bytes: Vec<u8>,
}

/// A file `-f` can't take, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// As given.
    pub path: PathBuf,
    pub why: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "can't read the attachment {}: {}. The run stops here rather than go on without it",
            self.path.display(),
            self.why
        )
    }
}

impl std::error::Error for Refused {}

fn io_why(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "there's no such file".into(),
        std::io::ErrorKind::PermissionDenied => "permission denied".into(),
        _ => e.to_string(),
    }
}

fn absolute(cwd: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

/// Whether a file, by its names ([`take`] passes the path as given and
/// as resolved), is guarded for the agent `agent` (the default agent
/// when `None` or unknown) under `config`: a built-in secret guard
/// protects it and no configured allow naming it lifts the guard.
/// Attaching never lifts a guard, nor does `--auto`.
pub fn guard(config: &crate::config::Config, agent: Option<&str>) -> impl Fn(&[String]) -> bool {
    let a = agent
        .and_then(|id| crate::agent::resolve(config, id))
        .or_else(|| crate::agent::resolve(config, &crate::agent::default_id(config)));
    let rules = a
        .map(|a| a.permissions)
        .unwrap_or_else(crate::permission::base_rules);
    let gate = crate::permission::Gate::new(
        rules,
        std::sync::Arc::new(crate::permission::Fixed(crate::permission::Reply::Reject(
            None,
        ))),
    );
    move |names: &[String]| gate.guarded("read", names) && !gate.allows("read", names)
}

/// Take `path` (relative to `cwd`; a symlink is followed): a regular file
/// this process can read, within [`MAX_BYTES`], that `guarded` (see
/// [`guard`]) doesn't refuse.
pub fn take(
    cwd: &Path,
    path: &Path,
    guarded: &dyn Fn(&[String]) -> bool,
) -> Result<Checked, Refused> {
    take_with(cwd, path, guarded, &mut || {})
}

/// [`take`], calling `between` after the file is opened and before the
/// path is seen to still lead to it: a test's seam for swapping it.
pub fn take_with(
    cwd: &Path,
    path: &Path,
    guarded: &dyn Fn(&[String]) -> bool,
    between: &mut dyn FnMut(),
) -> Result<Checked, Refused> {
    let no = |why: String| Refused {
        path: path.to_path_buf(),
        why,
    };
    if path.as_os_str().is_empty() {
        return Err(no("the path is empty".into()));
    }
    let abs = absolute(cwd, path);
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Opening a FIFO never waits for a writer.
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let f = opts.open(&abs).map_err(|e| no(io_why(&e)))?;
    let meta = f.metadata().map_err(|e| no(io_why(&e)))?;
    if meta.is_dir() {
        return Err(no("it's a folder, not a file".into()));
    }
    if !meta.is_file() {
        return Err(no(
            "it isn't a regular file (a FIFO, socket or device)".into()
        ));
    }
    if meta.len() > MAX_BYTES {
        return Err(no(too_big(meta.len())));
    }
    between();
    // Where the path leads now must be the file that was opened; the
    // guard then judges that path, so it judges the file that's read.
    let real = std::fs::canonicalize(&abs).map_err(|_| no(CHANGED.into()))?;
    let now = std::fs::symlink_metadata(&real).map_err(|_| no(CHANGED.into()))?;
    if !same_file(&now, &meta) {
        return Err(no(CHANGED.into()));
    }
    let mut names = vec![crate::tool::normalize(&abs).display().to_string()];
    let r = real.display().to_string();
    if !names.contains(&r) {
        names.push(r);
    }
    if guarded(&names) {
        return Err(no(GUARDED.into()));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    f.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| no(io_why(&e)))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(no(too_big(bytes.len() as u64)));
    }
    Ok(Checked {
        given: path.to_path_buf(),
        bytes,
    })
}

fn too_big(n: u64) -> String {
    format!("it's {n} bytes, over the {MAX_BYTES} bytes an attachment can be")
}

#[cfg(unix)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    a.len() == b.len() && a.is_file() == b.is_file()
}

#[cfg(test)]
#[path = "run_file_tests.rs"]
mod tests;
