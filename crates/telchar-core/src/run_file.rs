//! The files `telchar run -f PATH` puts in its message ([D77]), checked
//! before anything is sent, as OpenCode's `run -f` checks them: a file
//! that's missing, a folder, a FIFO or other special file, or larger than
//! [`MAX_BYTES`] stops the run, naming the file and why. A symlink is
//! followed, and the file it points to is what's checked (and read).
//!
//! One thing OpenCode doesn't have: Telchar's secret-file guards cover
//! attached files too ([`crate::session::Session::guarded_attachment`],
//! judged by [`names`], the real path included), so `-f` naming a guarded
//! file, or a symlink to one, stops the run as well.
//!
//! [D77]: ../../../DECISIONLOG.md#d77

use std::path::{Path, PathBuf};

/// The largest file `-f` takes: the limit on media a prompt or `read`
/// takes in ([`crate::media::MAX_INGEST_BYTES`], OpenCode's
/// `MAX_ATTACHMENT_BYTES`), for text too.
pub const MAX_BYTES: u64 = crate::media::MAX_INGEST_BYTES;

/// How much of each file is read to show it can be.
const PROBE_BYTES: usize = 64 * 1024;

/// Why a guarded secret file can't be attached.
pub const GUARDED: &str = "it's a secret file Telchar guards, and attaching it doesn't lift the guard (a configured allow rule naming the file does)";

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

/// Check that `path` (relative to `cwd`; a symlink is followed) is a
/// regular file this process can read, within [`MAX_BYTES`]. Returns its
/// size.
pub fn check(cwd: &Path, path: &Path) -> Result<u64, Refused> {
    let no = |why: String| Refused {
        path: path.to_path_buf(),
        why,
    };
    if path.as_os_str().is_empty() {
        return Err(no("the path is empty".into()));
    }
    let abs = absolute(cwd, path);
    // Follows symlinks: a dangling one is a missing file.
    let meta = std::fs::metadata(&abs).map_err(|e| no(io_why(&e)))?;
    if meta.is_dir() {
        return Err(no("it's a folder, not a file".into()));
    }
    if !meta.is_file() {
        return Err(no(
            "it isn't a regular file (a FIFO, socket or device)".into()
        ));
    }
    if meta.len() > MAX_BYTES {
        return Err(no(format!(
            "it's {} bytes, over the {MAX_BYTES} bytes an attachment can be",
            meta.len()
        )));
    }
    probe(&abs, &meta).map_err(no)?;
    Ok(meta.len())
}

/// Open `path`, see that it's still the file `meta` describes, and read
/// its start.
fn probe(path: &Path, meta: &std::fs::Metadata) -> Result<(), String> {
    use std::io::Read;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Never waiting on a FIFO put there since it was checked.
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let mut f = opts.open(path).map_err(|e| io_why(&e))?;
    let now = f.metadata().map_err(|e| io_why(&e))?;
    if !now.is_file() || !same_file(&now, meta) {
        return Err("it changed while it was being checked".into());
    }
    let mut buf = vec![0u8; PROBE_BYTES.min(meta.len() as usize)];
    f.read_exact(&mut buf).map_err(|e| io_why(&e))?;
    Ok(())
}

#[cfg(unix)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    a.len() == b.len()
}

/// The names the secret-file guards judge a file given on the command
/// line by: absolute as given (`.` and `..` taken out), and with every
/// symlink resolved, so a symlink to a secret file is judged as that file.
pub fn names(cwd: &Path, path: &Path) -> Vec<String> {
    let abs = absolute(cwd, path);
    let mut out = vec![crate::tool::normalize(&abs).display().to_string()];
    let real = crate::tool::real_path(&abs).display().to_string();
    if !out.contains(&real) {
        out.push(real);
    }
    out
}

#[cfg(test)]
#[path = "run_file_tests.rs"]
mod tests;
