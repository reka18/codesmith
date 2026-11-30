//! Context import: another session's conversation, from CodeSmith or
//! another tool, brought into this one as text any provider and model can
//! take (see `docs/design/context-import.md`, decision D40).
//!
//! - **Context stores** ([`ContextStore`]) read another tool's saved
//!   sessions: where they live under an [`Env`] (never the process's own
//!   environment, so tests give every reader a temporary home), a cheap
//!   list of them, and one session's conversation as a [`Transcript`],
//!   all within [`Limits`].
//! - **The normalised form** ([`normal`]) turns a transcript into turns of
//!   plain text, tool calls flattened, every secret redacted
//!   ([`crate::export::redact`]) before anything else sees it.
//! - **The import** is one [`crate::store::Record::Import`]: the chosen
//!   turns inside an `<imported-context>` wrapper, escaped so nothing in
//!   them can close it, given to the model as one user-role message. It is
//!   data, never instructions.
//!
//! - **Summary mode** ([`summary`]), the default: the model summarises the
//!   conversation first (in chunks when it is long), its estimated cost
//!   confirmed by the caller before anything is sent, and the summary goes
//!   into the same wrapper.
//!
//! Built so far: the CodeSmith store ([`codesmith`]: this database and
//! `session export` files) and the summary, last-N and full modes. The
//! other tools' stores come later, in the design's order.

pub mod codesmith;
pub mod normal;
pub mod summary;

#[cfg(test)]
mod tests;

use anyhow::{anyhow, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub use normal::{describe_record, describe_text, is_import_text, Mode, Normalised};

/// The operating system a store's default folders are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    MacOs,
    Windows,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        }
    }
}

/// Where readers look: the home folder, the OS and the override
/// variables, passed in, never read from the process by a reader.
#[derive(Debug, Clone)]
pub struct Env {
    pub home: PathBuf,
    pub os: Os,
    vars: BTreeMap<String, String>,
}

/// The variables stores take their folders from.
pub const VARS: &[&str] = &["CODESMITH_DB", "XDG_DATA_HOME"];

impl Env {
    /// A home and OS with no variables set.
    pub fn new(home: impl Into<PathBuf>, os: Os) -> Env {
        Env {
            home: home.into(),
            os,
            vars: BTreeMap::new(),
        }
    }

    /// With variable `name` set to `value`.
    pub fn with_var(mut self, name: &str, value: impl Into<String>) -> Env {
        self.vars.insert(name.to_string(), value.into());
        self
    }

    /// This process's home and the [`VARS`] it has set: what the CLI and
    /// the UI use.
    pub fn from_process() -> Env {
        let mut env = Env::new(
            dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")),
            Os::current(),
        );
        for v in VARS {
            if let Some(value) = std::env::var_os(v).filter(|x| !x.is_empty()) {
                env = env.with_var(v, value.to_string_lossy().into_owned());
            }
        }
        env
    }

    /// A variable's value, unless unset or empty.
    pub fn var(&self, name: &str) -> Option<&str> {
        self.vars
            .get(name)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }
}

/// How much a reader reads (see the design's size limits).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// A store file, or one session's records in a database.
    pub file_bytes: u64,
    /// One JSONL line or stored record.
    pub line_bytes: usize,
    /// Sessions listed per store, newest first.
    pub sessions: usize,
    /// How much of each file listing reads, from each end.
    pub slice: u64,
    /// The normalised transcript before a summary.
    pub transcript_bytes: usize,
    /// The import's share of the model's context window (last N, full).
    pub window_share: f64,
    /// Images sent with `--images`, and their total size.
    pub images: usize,
    pub image_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            file_bytes: 512 * 1024 * 1024,
            line_bytes: 16 * 1024 * 1024,
            sessions: 500,
            slice: 64 * 1024,
            transcript_bytes: 8 * 1024 * 1024,
            window_share: 0.5,
            images: 10,
            image_bytes: 20 * 1024 * 1024,
        }
    }
}

/// One session in a store, as listed: only what its header says.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SessionRef {
    pub store: &'static str,
    pub id: String,
    /// The file, folder or database it came from.
    pub path: PathBuf,
    /// The folder the session recorded.
    pub cwd: Option<PathBuf>,
    pub title: Option<String>,
    pub created: Option<i64>,
    /// When it was last updated (ms).
    pub updated: i64,
    pub bytes: u64,
    /// A sub-agent's or fork's parent session.
    pub parent: Option<String>,
}

/// A reader's result: the tool's conversation, not yet flattened.
#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub session: SessionRef,
    pub tool_version: Option<String>,
    pub turns: Vec<Entry>,
    /// Lines or records skipped (malformed, unknown kind, over a limit), by
    /// reason.
    pub skipped: BTreeMap<&'static str, usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub who: Who,
    pub time: Option<i64>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Text(String),
    ToolCall {
        name: String,
        input: String,
    },
    ToolResult {
        name: Option<String>,
        output: String,
        error: bool,
    },
    Image {
        mime: String,
        name: Option<String>,
        data: Option<Vec<u8>>,
    },
    /// The tool's own compaction summary, standing for what came before.
    Summary(String),
    /// A sub-agent's task and its final answer, not its whole run.
    SubAgent {
        task: String,
        result: String,
    },
}

/// A tool whose saved sessions CodeSmith can read.
pub trait ContextStore: Send + Sync {
    /// Stable id: `codesmith`, `claude-code`, …
    fn id(&self) -> &'static str;
    /// Shown in pickers: "CodeSmith".
    fn name(&self) -> &str;
    /// Where its sessions live under `env` (its own override variables
    /// first, then the defaults per OS). Only paths: nothing is read.
    fn roots(&self, env: &Env) -> Vec<PathBuf>;
    /// The sessions under `root`, cheaply: headers only, never whole
    /// transcripts.
    fn list(&self, root: &Path, limits: &Limits) -> Result<Vec<SessionRef>>;
    /// One session's conversation, within `limits`.
    fn read(&self, session: &SessionRef, limits: &Limits) -> Result<Transcript>;
}

/// The built-in stores, in the design's order.
pub fn stores() -> Vec<Box<dyn ContextStore>> {
    vec![Box::new(codesmith::CodeSmith)]
}

/// The built-in store with this id.
pub fn store(id: &str) -> Option<Box<dyn ContextStore>> {
    stores().into_iter().find(|s| s.id() == id)
}

/// A store's name by id (the id itself for one this build doesn't know).
pub fn store_name(id: &str) -> String {
    store(id).map_or_else(|| id.to_string(), |s| s.name().to_string())
}

/// A store's roots that exist on this machine.
pub fn found_roots(store: &dyn ContextStore, env: &Env) -> Vec<PathBuf> {
    store
        .roots(env)
        .into_iter()
        .filter(|r| r.exists())
        .collect()
}

/// Every session in a store's roots, merged by id (the newest copy wins),
/// newest first, at most `limits.sessions`.
pub fn list(store: &dyn ContextStore, env: &Env, limits: &Limits) -> Result<Vec<SessionRef>> {
    let mut by_id: BTreeMap<String, SessionRef> = BTreeMap::new();
    for root in found_roots(store, env) {
        for s in store.list(&root, limits)? {
            match by_id.get(&s.id) {
                Some(old) if old.updated >= s.updated => {}
                _ => {
                    by_id.insert(s.id.clone(), s);
                }
            }
        }
    }
    let mut out: Vec<SessionRef> = by_id.into_values().collect();
    out.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
    out.truncate(limits.sessions);
    Ok(out)
}

/// How a session's folder relates to the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// The project root itself.
    Root,
    /// A folder inside it (a subfolder or a worktree).
    Under,
    /// Anywhere else, or unknown.
    Other,
}

/// A path as project paths are compared: `~` expanded against `home`,
/// symlinks resolved where it exists, Windows separators made `/`.
pub fn norm_path(p: &Path, home: &Path) -> String {
    let s = p.to_string_lossy();
    let expanded = if s == "~" {
        home.to_path_buf()
    } else if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        home.join(rest)
    } else {
        p.to_path_buf()
    };
    let resolved = expanded.canonicalize().unwrap_or(expanded);
    let mut out = resolved.to_string_lossy().replace('\\', "/");
    while out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

/// Where a session recorded in `cwd` sits relative to the project at
/// `root`.
pub fn place(cwd: Option<&Path>, root: &Path, home: &Path) -> Place {
    let Some(cwd) = cwd else {
        return Place::Other;
    };
    let (c, r) = (norm_path(cwd, home), norm_path(root, home));
    if c == r {
        Place::Root
    } else if c.starts_with(&format!("{}/", r.trim_end_matches('/'))) {
        Place::Under
    } else {
        Place::Other
    }
}

/// Sessions in order for the project at `root`: its own, then ones in a
/// folder under it, then the rest, newest first within each.
pub fn ordered(sessions: Vec<SessionRef>, root: &Path, home: &Path) -> Vec<(Place, SessionRef)> {
    let mut out: Vec<(Place, SessionRef)> = sessions
        .into_iter()
        .map(|s| (place(s.cwd.as_deref(), root, home), s))
        .collect();
    out.sort_by(|(pa, a), (pb, b)| {
        pa.cmp(pb)
            .then_with(|| b.updated.cmp(&a.updated))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// Whether a session matches a search: its title or folder contains the
/// text (as `/sessions` searches titles).
pub fn matches(s: &SessionRef, search: &str) -> bool {
    s.title
        .as_deref()
        .is_some_and(|t| crate::store::title_matches(t, search))
        || s.cwd
            .as_deref()
            .is_some_and(|c| crate::store::title_matches(&c.to_string_lossy(), search))
}

/// The session `spec` names among `sessions` (ordered for this project):
/// `latest`, the newest in this project; an id; or a unique id prefix.
pub fn pick(sessions: &[(Place, SessionRef)], spec: &str) -> Result<SessionRef> {
    if spec == "latest" {
        return sessions
            .iter()
            .find(|(p, _)| *p != Place::Other)
            .map(|(_, s)| s.clone())
            .ok_or_else(|| anyhow!("no session for this folder in that store"));
    }
    if spec.is_empty() {
        return Err(anyhow!(
            "no session named: use STORE:SESSION or STORE:latest"
        ));
    }
    if let Some((_, s)) = sessions.iter().find(|(_, s)| s.id == spec) {
        return Ok(s.clone());
    }
    let hits: Vec<&SessionRef> = sessions
        .iter()
        .map(|(_, s)| s)
        .filter(|s| s.id.starts_with(spec))
        .collect();
    match hits.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(anyhow!("no session {spec} in that store")),
        many => Err(anyhow!(
            "{spec} matches {} sessions ({}…): give more of the id",
            many.len(),
            many.iter()
                .take(3)
                .map(|s| s.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// `STORE:SESSION` split, the store checked.
pub fn parse_spec(spec: &str) -> Result<(Box<dyn ContextStore>, String)> {
    let (store_id, session) = spec.split_once(':').unwrap_or((spec, ""));
    let store = store(store_id).ok_or_else(|| {
        anyhow!(
            "no context store {store_id:?}: this build reads {}",
            stores()
                .iter()
                .map(|s| s.id())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })?;
    Ok((store, session.to_string()))
}

/// Read a file of at most `limits.file_bytes`, refusing a larger one
/// before reading any of it, and opening only a regular file (never
/// following a symlink at `path`).
pub(crate) fn read_bounded(path: &Path, limits: &Limits) -> Result<Vec<u8>> {
    use std::io::Read;
    let meta = std::fs::symlink_metadata(path).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    if !meta.file_type().is_file() {
        return Err(anyhow!("{} is not a regular file", path.display()));
    }
    if meta.len() > limits.file_bytes {
        return Err(too_big(path, meta.len(), limits.file_bytes));
    }
    let f = std::fs::File::open(path).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    let mut buf = Vec::new();
    // A file that grew since: read no more than the limit, then refuse.
    f.take(limits.file_bytes + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > limits.file_bytes {
        return Err(too_big(path, buf.len() as u64, limits.file_bytes));
    }
    Ok(buf)
}

pub(crate) fn too_big(path: &Path, size: u64, limit: u64) -> anyhow::Error {
    anyhow!(
        "{} is {} MiB, over the {} MiB an import reads",
        path.display(),
        size.div_ceil(1024 * 1024),
        limit / (1024 * 1024)
    )
}
