//! The gateway's connection log (D94): one line per event, for working out
//! why a phone can't connect. It says when, which device (the first 10
//! characters of its node id), on which protocol, by which path (a direct
//! address or a relay), whether it's paired, and how the connection ended;
//! and the gateway's own start, port, relay and stop. Never anything a
//! phone sent.
//!
//! In the state folder as `remote/gateway.log` (only readable by you),
//! kept under [`MAX`]: past it, the file moves to `gateway.log.1` (the one
//! before that is dropped). `telchar remote log` prints it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// How big the log grows before it's rotated.
pub const MAX: u64 = 1024 * 1024;

/// Where the gateway logs, by default.
pub fn default_path() -> PathBuf {
    crate::paths::state_dir().join("remote").join("gateway.log")
}

/// The log: a file, or nowhere.
pub struct Log {
    path: Option<PathBuf>,
    lock: Mutex<()>,
}

impl Log {
    /// A log written to `path`, or none.
    pub fn new(path: Option<PathBuf>) -> Log {
        Log {
            path,
            lock: Mutex::new(()),
        }
    }

    /// Append `event` with its fields, as `<UTC time> <event> k=v …`. A value
    /// with spaces or quotes is quoted. Failing to write is ignored: the log
    /// never stops the gateway.
    pub fn line(&self, event: &str, fields: &[(&str, String)]) {
        let Some(path) = &self.path else { return };
        let _g = self.lock.lock().unwrap();
        let mut s = format!(
            "{} {event}",
            chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ")
        );
        for (k, v) in fields {
            s.push(' ');
            s.push_str(k);
            s.push('=');
            s.push_str(&value(v));
        }
        s.push('\n');
        let _ = append(path, &s);
    }
}

/// A field's value as written: bare when it's one plain word, else quoted
/// with `"` and `\` escaped, and line breaks never written raw.
pub fn value(v: &str) -> String {
    let plain = !v.is_empty()
        && v.chars()
            .all(|c| !c.is_whitespace() && c != '"' && c != '\\' && !c.is_control());
    if plain {
        return v.to_string();
    }
    let mut q = String::from("\"");
    for c in v.chars() {
        match c {
            '"' => q.push_str("\\\""),
            '\\' => q.push_str("\\\\"),
            '\n' => q.push_str("\\n"),
            '\r' => q.push_str("\\r"),
            c if c.is_control() => q.push(' '),
            c => q.push(c),
        }
    }
    q.push('"');
    q
}

/// A node id as the log shows it: its first 10 characters.
pub fn short(id: &str) -> String {
    id.chars().take(10).collect()
}

fn append(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        #[cfg(unix)]
        crate::daemon::fs::secure_dir(dir)?;
        #[cfg(not(unix))]
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() + line.len() as u64 > MAX) {
        let mut old = path.as_os_str().to_owned();
        old.push(".1");
        let _ = std::fs::rename(path, PathBuf::from(old));
    }
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)?.write_all(line.as_bytes())
}

/// The last `n` lines of the log at `path` (and its rotated part before
/// it, when the current one has fewer).
pub fn tail(path: &Path, n: usize) -> Vec<String> {
    let read = |p: &Path| {
        std::fs::read_to_string(p)
            .map(|s| s.lines().map(str::to_string).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    let mut old = path.as_os_str().to_owned();
    old.push(".1");
    let mut lines = read(path);
    if lines.len() < n {
        let mut before = read(Path::new(&old));
        before.append(&mut lines);
        lines = before;
    }
    let skip = lines.len().saturating_sub(n);
    lines.split_off(skip)
}

#[cfg(test)]
#[path = "gwlog_tests.rs"]
mod tests;
