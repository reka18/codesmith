//! The Claude Code context store: the transcripts Claude Code keeps under
//! `~/.claude/projects/<project>/<session id>.jsonl` (`$CLAUDE_CONFIG_DIR`
//! moves the whole tree).
//!
//! Anthropic documents where the transcripts live but calls their line
//! format internal, so this reader is defensive throughout:
//!
//! - **Only files it found by listing the root:** `<project>/<id>.jsonl`,
//!   one level down, never through a symlink (a linked project folder or
//!   file is skipped; a file is opened with `O_NOFOLLOW`). Paths a line
//!   names (attachments, other sessions) are never opened. Set-aside copies
//!   (`*.orphaned-*`, `*.superseded-*`), old sub-agent files (`agent-*`)
//!   and the sub-agent folders aren't listed. Nothing is ever written.
//! - **Bounded:** a file over `limits.file_bytes` is refused before it is
//!   read, with its size; a line over `limits.line_bytes` keeps its place
//!   in the conversation's chain but its content (a title or folder too)
//!   is skipped and counted; a title is clipped to 200 characters, and an
//!   id, folder or time too long to be one is ignored;
//!   JSON nested past `serde_json`'s limit is skipped; listing reads at
//!   most `limits.slice` from each end of the newest `limits.sessions`
//!   files.
//! - **Tolerant:** a line that isn't JSON, a field of the wrong type, an
//!   unknown line kind or block type, invalid UTF-8 and an incomplete last
//!   line (Claude Code still writing) are skipped and counted, never fatal.
//!
//! What is read: the chain from the newest main-thread `user` or
//! `assistant` line back through `parentUuid` (as `claude --resume`
//! rebuilds it), with cycles cut. It stops at a compaction boundary, where
//! the summary Claude Code wrote (`isCompactSummary`) stands for what came
//! before. Text, tool calls with their results, a `Task`/`Agent` sub-agent
//! as its task and answer, and images named (their data dropped). Left out:
//! `isMeta` lines (Claude Code's injected caveats and command output), the
//! slash commands and their local output, API error notices, `thinking`
//! blocks, sidechain lines, `attachment` and `system` lines and every
//! metadata kind but the titles. The title is the `custom-title`, else the
//! `ai-title`, else the latest `summary` line, else the first prompt.

use super::{Block, ContextStore, Entry, Env, Limits, Place, SessionRef, Transcript, Who};
use anyhow::{anyhow, Result};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

pub struct ClaudeCode;

pub const ID: &str = "claude-code";

/// At most this many folder entries are looked at in a listing, so a
/// store with a pathological number of files is still listed quickly.
const MAX_ENTRIES: usize = 200_000;

/// Line kinds Claude Code writes that aren't the conversation: skipped
/// without being counted. Any other kind is counted as unknown.
const KNOWN: &[&str] = &[
    "user",
    "assistant",
    "system",
    "attachment",
    "progress",
    "summary",
    "custom-title",
    "ai-title",
    "tag",
    "last-prompt",
    "file-history-snapshot",
    "queue-operation",
    "continued-in",
    "agent-name",
    "agent-color",
    "agent-setting",
    "mode",
    "pr-link",
    "worktree-state",
];

/// The tools whose result is a sub-agent's answer.
const SUBAGENT_TOOLS: &[&str] = &["Task", "Agent"];

impl ContextStore for ClaudeCode {
    fn id(&self) -> &'static str {
        ID
    }

    fn name(&self) -> &str {
        "Claude Code"
    }

    /// `$CLAUDE_CONFIG_DIR/projects`, else `~/.claude/projects` (on
    /// Windows too: `%USERPROFILE%\.claude`). The variable moves the whole
    /// tree, so it replaces the default rather than joining it.
    fn roots(&self, env: &Env) -> Vec<PathBuf> {
        let config = env
            .var("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| env.home.join(".claude"));
        vec![config.join("projects")]
    }

    fn list(&self, root: &Path, limits: &Limits) -> Result<Vec<SessionRef>> {
        self.list_where(root, limits, &|_| true)
    }

    fn list_where(
        &self,
        root: &Path,
        limits: &Limits,
        may_read: &dyn Fn(&Path) -> bool,
    ) -> Result<Vec<SessionRef>> {
        list_root(root, limits, may_read)
    }

    fn read(&self, session: &SessionRef, limits: &Limits) -> Result<Transcript> {
        read_session(session, limits)
    }

    fn unopened(&self, path: &Path) -> Option<SessionRef> {
        let id = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(session_file_id)?;
        // The folder entry only, never following a link.
        let meta = std::fs::symlink_metadata(path)
            .ok()
            .filter(|m| m.file_type().is_file())?;
        Some(SessionRef {
            store: ID,
            id: id.to_string(),
            path: path.to_path_buf(),
            cwd: None,
            title: None,
            created: None,
            updated: modified_ms(&meta),
            bytes: meta.len(),
            parent: None,
            unopened: true,
        })
    }

    fn unopened_place(&self, path: &Path, project: &Path, home: &Path) -> Place {
        folder_place(path, project, home)
    }
}

/// A file's modification time in milliseconds (0 when unknown).
fn modified_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64)
}

/// Claude Code's folder name for a project at `path`: every character
/// but an ASCII letter or digit made `-` (one per UTF-16 unit, as its
/// JavaScript does).
fn folder_name(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else {
            for _ in 0..c.len_utf16() {
                out.push('-');
            }
        }
    }
    out
}

/// Where the transcript at `path` was recorded relative to the project at
/// `project`, by the name of its folder alone (Claude Code keeps a
/// project's sessions in a folder named after its path, see
/// [`folder_name`]): [`Place::Root`] when that is the project's folder,
/// else [`Place::Other`]. A folder below the project can't be told from a
/// sibling by name (`/a/b/c` and `/a/b-c` share one), nor can a very long
/// path's, which Claude Code shortens.
pub fn folder_place(path: &Path, project: &Path, home: &Path) -> Place {
    let Some(name) = path
        .parent()
        .and_then(|d| d.file_name())
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
    else {
        return Place::Other;
    };
    let resolved = super::norm_path(project, home);
    let written = {
        let s = project.to_string_lossy();
        let s = match s.strip_prefix("~/") {
            Some(rest) => format!("{}/{rest}", home.display()),
            None if s == "~" => home.display().to_string(),
            None => s.into_owned(),
        };
        let mut s = s.replace('\\', "/");
        while s.len() > 1 && s.ends_with('/') {
            s.pop();
        }
        s
    };
    if [resolved, written].iter().any(|p| folder_name(p) == name) {
        Place::Root
    } else {
        Place::Other
    }
}

/// A session id as Claude Code names its files: letters, digits, `-` and
/// `_`, at most 128 characters.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The session id of a transcript's file name, if it is one this reader
/// lists: `<id>.jsonl`, not a set-aside copy or an old sub-agent file.
pub fn session_file_id(name: &str) -> Option<&str> {
    let id = name.strip_suffix(".jsonl")?;
    if id.starts_with("agent-") || !valid_id(id) {
        return None;
    }
    Some(id)
}

/// The characters a title keeps (more are clipped, with `…`).
pub const TITLE_CHARS: usize = 200;

/// What a top-level field held, as far as a [`Head`] keeps it.
enum Scalar {
    Text(String),
    Bool(bool),
    Other,
}

/// Reads one field without copying more than it keeps: a string of at
/// most `N` bytes (with `CLIP`, its first `N` characters and `…`), a
/// bool; anything else (a longer string, a number, an array, an object)
/// is skipped in place.
struct ScalarVisitor<const N: usize, const CLIP: bool>;

impl<'de, const N: usize, const CLIP: bool> serde::de::Visitor<'de> for ScalarVisitor<N, CLIP> {
    type Value = Scalar;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Scalar, E> {
        Ok(if CLIP {
            Scalar::Text(clip(v, N))
        } else if v.len() <= N {
            Scalar::Text(v.to_string())
        } else {
            Scalar::Other
        })
    }

    fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<Scalar, E> {
        Ok(Scalar::Bool(v))
    }

    fn visit_i64<E: serde::de::Error>(self, _: i64) -> std::result::Result<Scalar, E> {
        Ok(Scalar::Other)
    }

    fn visit_u64<E: serde::de::Error>(self, _: u64) -> std::result::Result<Scalar, E> {
        Ok(Scalar::Other)
    }

    fn visit_f64<E: serde::de::Error>(self, _: f64) -> std::result::Result<Scalar, E> {
        Ok(Scalar::Other)
    }

    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Scalar, E> {
        Ok(Scalar::Other)
    }

    fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Scalar, E> {
        Ok(Scalar::Other)
    }

    fn visit_some<D: serde::Deserializer<'de>>(
        self,
        d: D,
    ) -> std::result::Result<Scalar, D::Error> {
        d.deserialize_any(self)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(
        self,
        mut a: A,
    ) -> std::result::Result<Scalar, A::Error> {
        while a.next_element::<serde::de::IgnoredAny>()?.is_some() {}
        Ok(Scalar::Other)
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(
        self,
        mut a: A,
    ) -> std::result::Result<Scalar, A::Error> {
        while a
            .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
            .is_some()
        {}
        Ok(Scalar::Other)
    }
}

/// `v`'s first `n` characters, with `…` when there were more.
fn clip(v: &str, n: usize) -> String {
    match v.char_indices().nth(n) {
        Some((at, _)) => format!("{}…", &v[..at]),
        None => v.to_string(),
    }
}

/// A string field of at most `N` bytes (`CLIP`: clipped to `N`
/// characters instead); a longer one, or a value of another type, is the
/// same as a missing one.
struct Str<const N: usize, const CLIP: bool = false>(Option<String>);

impl<const N: usize, const CLIP: bool> Default for Str<N, CLIP> {
    fn default() -> Self {
        Str(None)
    }
}

impl<'de, const N: usize, const CLIP: bool> Deserialize<'de> for Str<N, CLIP> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(match d.deserialize_any(ScalarVisitor::<N, CLIP>)? {
            Scalar::Text(s) => Str(Some(s)),
            _ => Str(None),
        })
    }
}

/// A bool field; a value of another type is the same as a missing one.
#[derive(Default)]
struct Flag(Option<bool>);

impl<'de> Deserialize<'de> for Flag {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(match d.deserialize_any(ScalarVisitor::<0, false>)? {
            Scalar::Bool(b) => Flag(Some(b)),
            _ => Flag(None),
        })
    }
}

/// An id (a line's uuid, a session id): longer than any Claude Code
/// writes is no id.
type Id = Str<128>;
/// A title, clipped.
type Title = Str<TITLE_CHARS, true>;

/// A line's top-level fields, without its `message` (never parsed here),
/// each bounded (see [`Str`]), so a huge line costs no allocation beyond
/// these.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Head {
    #[serde(rename = "type")]
    kind: Str<64>,
    uuid: Id,
    parent_uuid: Id,
    is_sidechain: Flag,
    is_meta: Flag,
    is_compact_summary: Flag,
    is_api_error_message: Flag,
    timestamp: Str<64>,
    /// A path: longer than any system allows is no folder.
    cwd: Str<4096>,
    version: Str<64>,
    custom_title: Title,
    ai_title: Title,
    summary: Title,
    continued_in_session_id: Id,
}

fn parse_head(line: &[u8]) -> Option<Head> {
    // Only an object: a struct also takes an array.
    if line.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return None;
    }
    serde_json::from_slice(line).ok()
}

/// Milliseconds of an RFC 3339 timestamp.
fn millis(t: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(t)
        .ok()
        .map(|d| d.timestamp_millis())
}

/// The lines of `buf`, each with whether it ended with a newline. `\r`
/// before a newline is dropped.
fn lines(buf: &[u8]) -> impl Iterator<Item = (&[u8], bool)> {
    let ends = buf.last() == Some(&b'\n');
    let n = buf.split(|b| *b == b'\n').count();
    buf.split(|b| *b == b'\n')
        .enumerate()
        .map(move |(i, l)| {
            let complete = i + 1 < n || ends;
            (l.strip_suffix(b"\r").unwrap_or(l), complete)
        })
        .filter(|(l, _)| !l.iter().all(u8::is_ascii_whitespace))
}

/// Text Claude Code puts in a user line itself: a slash command's name
/// and arguments, its local output, the caveat before them.
fn injected(text: &str) -> bool {
    let t = text.trim_start();
    [
        "<command-name>",
        "<command-message>",
        "<command-args>",
        "<local-command-stdout>",
        "<local-command-stderr>",
        "<local-command-caveat>",
    ]
    .iter()
    .any(|p| t.starts_with(p))
}

/// What one line said, as far as the chain needs.
struct Line {
    start: usize,
    end: usize,
    /// For a `user` or `assistant` line.
    who: Option<Who>,
    uuid: Box<str>,
    parent: Option<Box<str>>,
    sidechain: bool,
    /// Left out by design: Claude Code's own text.
    own: bool,
    compact_summary: bool,
    time: Option<i64>,
    /// Over the line limit: its place is kept, its content skipped.
    big: bool,
}

impl Line {
    fn conversational(&self) -> bool {
        self.who.is_some() && !self.sidechain
    }
}

/// Titles and folders a session's lines carry.
#[derive(Default)]
struct Meta {
    custom_title: Option<String>,
    ai_title: Option<String>,
    summary: Option<String>,
    cwd: Option<String>,
    version: Option<String>,
    created: Option<i64>,
    updated: Option<i64>,
    continued_in: Option<String>,
}

impl Meta {
    /// Take what `h` says: titles and the update time from the latest
    /// line, the folder and creation time from the first.
    fn take(&mut self, h: &Head) {
        if let Some(t) = h.custom_title.0.as_deref().filter(|t| !t.trim().is_empty()) {
            self.custom_title = Some(t.to_string());
        }
        if let Some(t) = h.ai_title.0.as_deref().filter(|t| !t.trim().is_empty()) {
            self.ai_title = Some(t.to_string());
        }
        if h.kind.0.as_deref() == Some("summary") {
            if let Some(t) = h.summary.0.as_deref().filter(|t| !t.trim().is_empty()) {
                self.summary = Some(t.to_string());
            }
        }
        if self.cwd.is_none() {
            self.cwd = h.cwd.0.clone().filter(|c| !c.is_empty());
        }
        if let Some(v) = &h.version.0 {
            self.version = Some(v.clone());
        }
        if let Some(t) = h.timestamp.0.as_deref().and_then(millis) {
            self.created.get_or_insert(t);
            self.updated = Some(self.updated.map_or(t, |u| u.max(t)));
        }
        if let Some(s) = &h.continued_in_session_id.0 {
            self.continued_in = Some(s.clone());
        }
    }

    fn title(&self) -> Option<String> {
        self.custom_title
            .clone()
            .or_else(|| self.ai_title.clone())
            .or_else(|| self.summary.clone())
    }
}

/// A title from a first prompt: its first line, at most 100 characters.
fn prompt_title(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let mut t: String = line.chars().take(100).collect();
    if line.chars().count() > 100 {
        t.push('…');
    }
    Some(t)
}

/// The text a user line's `message` holds that the user wrote (not tool
/// results, not Claude Code's own text).
fn user_text(v: &Value) -> Option<String> {
    let content = v.get("message")?.get("content")?;
    let texts: Vec<&str> = match content {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect(),
        _ => vec![],
    };
    texts
        .into_iter()
        .find(|t| !t.trim().is_empty() && !injected(t))
        .map(str::to_string)
}

// ---- listing ----

struct Candidate {
    id: String,
    path: PathBuf,
    bytes: u64,
    modified: i64,
}

fn list_root(
    root: &Path,
    limits: &Limits,
    may_read: &dyn Fn(&Path) -> bool,
) -> Result<Vec<SessionRef>> {
    let projects =
        std::fs::read_dir(root).map_err(|e| anyhow!("listing {}: {e}", root.display()))?;
    let mut found: Vec<Candidate> = Vec::new();
    let mut seen = 0usize;
    'projects: for p in projects.flatten() {
        // `file_type` doesn't follow a link: a linked folder is skipped.
        if !p.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(p.path()) else {
            continue;
        };
        for f in files.flatten() {
            seen += 1;
            if seen > MAX_ENTRIES {
                break 'projects;
            }
            if !f.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let name = f.file_name();
            let Some(id) = name.to_str().and_then(session_file_id) else {
                continue;
            };
            let Ok(meta) = f.metadata() else {
                continue;
            };
            let modified = modified_ms(&meta);
            found.push(Candidate {
                id: id.to_string(),
                path: f.path(),
                bytes: meta.len(),
                modified,
            });
        }
    }
    // The newest first, by the file's time: only those are opened.
    found.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.id.cmp(&b.id)));
    let mut out = Vec::new();
    for c in found {
        if out.len() >= limits.sessions {
            break;
        }
        if !may_read(&c.path) {
            continue;
        }
        if let Some(s) = list_one(&c, limits) {
            out.push(s);
        }
    }
    // A session continued in another shows as its successor.
    let ids: HashSet<String> = out.iter().map(|s| s.id.clone()).collect();
    out.retain(|s| {
        s.parent
            .as_deref()
            .and_then(|p| p.strip_prefix("continued-in:"))
            .is_none_or(|next| !ids.contains(next))
    });
    for s in &mut out {
        if s.parent
            .as_deref()
            .is_some_and(|p| p.starts_with("continued-in:"))
        {
            s.parent = None;
        }
    }
    Ok(out)
}

/// The first and last `slice` bytes of a file (the whole file when it is
/// at most twice that), never following a link.
fn slices(path: &Path, slice: u64) -> Result<(Vec<u8>, Option<Vec<u8>>, u64)> {
    use std::io::{Read, Seek, SeekFrom};
    let (mut f, meta) = super::open_regular(path)?;
    let len = meta.len();
    let mut head = Vec::new();
    (&mut f).take(slice.min(len)).read_to_end(&mut head)?;
    #[cfg(test)]
    super::probe::read(head.len() as u64);
    if len <= slice.saturating_mul(2) {
        // Read the rest (at most `slice` more) as the same buffer.
        let mut rest = Vec::new();
        f.take(slice).read_to_end(&mut rest)?;
        #[cfg(test)]
        super::probe::read(rest.len() as u64);
        head.extend(rest);
        return Ok((head, None, len));
    }
    f.seek(SeekFrom::Start(len - slice))?;
    let mut tail = Vec::new();
    f.take(slice).read_to_end(&mut tail)?;
    #[cfg(test)]
    super::probe::read(tail.len() as u64);
    Ok((head, Some(tail), len))
}

/// One file's listing, from the slices: `None` when it holds no main
/// conversation in them (only metadata, or an old sub-agent's lines).
fn list_one(c: &Candidate, limits: &Limits) -> Option<SessionRef> {
    let (head, tail, _) = slices(&c.path, limits.slice).ok()?;
    let mut meta = Meta::default();
    let mut first_prompt: Option<String> = None;
    let mut conversation = false;
    // A line the slices cut or that is over the limit: what it is isn't
    // known, so the file may still hold a conversation.
    let mut unread = false;
    let mut take = |buf: &[u8], drop_first: bool, drop_last: bool, meta: &mut Meta| {
        let mut ls: Vec<(&[u8], bool)> = lines(buf).collect();
        if drop_first && !ls.is_empty() {
            ls.remove(0);
            unread = true;
        }
        for (l, complete) in ls {
            if (drop_last && !complete) || l.len() > limits.line_bytes {
                unread = true;
                continue;
            }
            let Some(h) = parse_head(l) else {
                continue;
            };
            meta.take(&h);
            let kind = h.kind.0.as_deref();
            if !matches!(kind, Some("user" | "assistant")) || h.uuid.0.is_none() {
                continue;
            }
            // An old sub-agent's lines, in its own file or this one.
            if h.is_sidechain.0 == Some(true) {
                continue;
            }
            conversation = true;
            if first_prompt.is_none()
                && kind == Some("user")
                && h.is_meta.0 != Some(true)
                && h.is_compact_summary.0 != Some(true)
            {
                first_prompt = serde_json::from_slice::<Value>(l)
                    .ok()
                    .as_ref()
                    .and_then(user_text)
                    .and_then(|t| prompt_title(&t));
            }
        }
    };
    // A head slice cut mid-line ends with an incomplete line; a tail slice
    // starts with one.
    take(&head, false, tail.is_some(), &mut meta);
    if let Some(t) = &tail {
        // The first line's folder and time, the latest titles.
        let cwd = meta.cwd.take();
        let (custom, ai, summary) = (
            meta.custom_title.take(),
            meta.ai_title.take(),
            meta.summary.take(),
        );
        take(t, true, false, &mut meta);
        meta.cwd = cwd.or(meta.cwd.take());
        meta.custom_title = meta.custom_title.take().or(custom);
        meta.ai_title = meta.ai_title.take().or(ai);
        meta.summary = meta.summary.take().or(summary);
    }
    // Only metadata, or only a sub-agent's lines, in a file read whole
    // (one with lines the slices cut is listed: reading it tells).
    if !conversation && !unread {
        return None;
    }
    Some(SessionRef {
        store: ID,
        id: c.id.clone(),
        path: c.path.clone(),
        cwd: meta.cwd.clone().map(PathBuf::from),
        title: meta.title().or(first_prompt),
        created: meta.created,
        updated: meta.updated.unwrap_or(c.modified).max(0),
        bytes: c.bytes,
        // Marks a stub continued elsewhere, for `list_root` to hide.
        parent: meta.continued_in.map(|n| format!("continued-in:{n}")),
        unopened: false,
    })
}

// ---- reading ----

fn read_session(session: &SessionRef, limits: &Limits) -> Result<Transcript> {
    let path = &session.path;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(session_file_id);
    if name.is_none() {
        return Err(anyhow!("{} isn't a Claude Code transcript", path.display()));
    }
    // The project folder itself must not be a link (the file is opened
    // with `O_NOFOLLOW`).
    if let Some(dir) = path.parent() {
        if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(anyhow!("{} is reached through a link", path.display()));
        }
    }
    let buf = super::read_bounded(path, limits)?;
    let mut skipped: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut meta = Meta::default();
    let mut all: Vec<Line> = Vec::new();
    for (l, complete) in lines(&buf) {
        let start = offset_of(&buf, l);
        let end = start + l.len();
        let Some(h) = parse_head(l) else {
            let why = if complete {
                if l.len() > limits.line_bytes {
                    "over the size limit"
                } else {
                    "malformed"
                }
            } else {
                "incomplete last line"
            };
            *skipped.entry(why).or_default() += 1;
            continue;
        };
        // A line over the limit says nothing of the session (no title,
        // folder or time): only its place in the chain is kept.
        let big = l.len() > limits.line_bytes;
        if !big {
            meta.take(&h);
        }
        let kind = h.kind.0.as_deref();
        match kind {
            None => *skipped.entry("malformed").or_default() += 1,
            Some(k) if !KNOWN.contains(&k) => *skipped.entry("unknown kind").or_default() += 1,
            _ => {}
        }
        // Only a line with a uuid can be in the chain: the rest (metadata,
        // and anything without one) costs nothing beyond what it said.
        let Some(uuid) = h.uuid.0 else {
            if big {
                *skipped.entry("over the size limit").or_default() += 1;
            }
            continue;
        };
        if all.len() >= limits.lines {
            return Err(anyhow!(
                "{} has more than {} lines, over what an import reads",
                path.display(),
                limits.lines
            ));
        }
        all.push(Line {
            start,
            end,
            own: h.is_meta.0 == Some(true) || h.is_api_error_message.0 == Some(true),
            compact_summary: h.is_compact_summary.0 == Some(true),
            sidechain: h.is_sidechain.0 == Some(true),
            time: h.timestamp.0.as_deref().and_then(millis),
            who: match kind {
                Some("user") => Some(Who::User),
                Some("assistant") => Some(Who::Assistant),
                _ => None,
            },
            uuid: uuid.into_boxed_str(),
            parent: h.parent_uuid.0.map(String::into_boxed_str),
            big,
        });
    }
    #[cfg(test)]
    super::probe::kept(all.len());
    let chain = chain(&all, &mut skipped);
    let mut b = Builder::default();
    let mut first_prompt = None;
    for i in chain {
        let line = &all[i];
        if !line.conversational() || line.own {
            continue;
        }
        if line.big {
            *skipped.entry("over the size limit").or_default() += 1;
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&buf[line.start..line.end]) else {
            *skipped.entry("malformed").or_default() += 1;
            continue;
        };
        if line.who == Some(Who::User) {
            if line.compact_summary {
                if let Some(s) = content_text(v.get("message").and_then(|m| m.get("content"))) {
                    b.entries.push(Entry {
                        who: Who::User,
                        time: line.time,
                        blocks: vec![Block::Summary(s)],
                    });
                }
                continue;
            }
            if first_prompt.is_none() {
                first_prompt = user_text(&v);
            }
            b.user(&v, line.time);
        } else {
            b.assistant(&v, line.time);
        }
    }
    let mut s = session.clone();
    s.cwd = meta.cwd.clone().map(PathBuf::from).or(s.cwd);
    s.title = meta
        .title()
        .or_else(|| first_prompt.as_deref().and_then(prompt_title))
        .or(s.title);
    s.created = meta.created.or(s.created);
    s.updated = meta.updated.unwrap_or(s.updated);
    s.bytes = buf.len() as u64;
    s.parent = None;
    s.unopened = false;
    Ok(Transcript {
        session: s,
        tool_version: meta.version,
        turns: b.entries,
        skipped,
    })
}

/// Where `part`, a slice of `buf`, starts in it.
fn offset_of(buf: &[u8], part: &[u8]) -> usize {
    part.as_ptr() as usize - buf.as_ptr() as usize
}

/// The main conversation: from the newest main-thread `user` or
/// `assistant` line back through `parentUuid` over lines of any kind
/// (a `system` or `progress` line can sit between two messages), oldest
/// first. A cycle ends it; so does a parent that isn't in the file
/// (counted), and the null parent at a compaction boundary.
fn chain(all: &[Line], skipped: &mut BTreeMap<&'static str, usize>) -> Vec<usize> {
    let mut by_id: HashMap<&str, usize> = HashMap::new();
    for (i, l) in all.iter().enumerate() {
        by_id.insert(&l.uuid, i);
    }
    let Some(mut at) = all.iter().rposition(Line::conversational) else {
        return Vec::new();
    };
    let mut out = vec![at];
    let mut seen: HashSet<usize> = HashSet::from([at]);
    while let Some(parent) = all[at].parent.as_deref() {
        match by_id.get(parent) {
            Some(&p) if seen.insert(p) => {
                out.push(p);
                at = p;
            }
            Some(_) => {
                *skipped.entry("a cycle in the chain").or_default() += 1;
                break;
            }
            None => {
                *skipped.entry("earlier lines missing").or_default() += 1;
                break;
            }
        }
    }
    out.reverse();
    out
}

/// The text of a message's `content`: a string, or its text blocks.
fn content_text(content: Option<&Value>) -> Option<String> {
    let t = match content? {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    (!t.trim().is_empty()).then_some(t)
}

/// A tool result's `content` as text: a string, or text blocks with any
/// images named.
fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|b| match b.get("type").and_then(Value::as_str) {
                Some("text") => b.get("text").and_then(Value::as_str).map(str::to_string),
                Some("image") => Some(format!("[image: {}]", media_type(b))),
                Some("document") => Some(format!("[file: {}]", media_type(b))),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn media_type(block: &Value) -> String {
    block
        .get("source")
        .and_then(|s| s.get("media_type"))
        .and_then(Value::as_str)
        .unwrap_or("image")
        .to_string()
}

/// Builds entries, placing each tool result after its call (a sub-agent's
/// call and answer as one block).
#[derive(Default)]
struct Builder {
    entries: Vec<Entry>,
    /// Calls waiting for a result, by id: (entry, block, name, input).
    calls: HashMap<String, (usize, usize, String, Value)>,
}

fn blocks_of(v: &Value) -> Vec<Value> {
    match v.get("message").and_then(|m| m.get("content")) {
        Some(Value::String(s)) => vec![serde_json::json!({"type": "text", "text": s})],
        Some(Value::Array(a)) => a.clone(),
        _ => vec![],
    }
}

impl Builder {
    fn assistant(&mut self, v: &Value, time: Option<i64>) {
        let at = self.entries.len();
        let mut blocks = Vec::new();
        let mut results = Vec::new();
        for b in blocks_of(v) {
            let kind = b.get("type").and_then(Value::as_str).unwrap_or_default();
            match kind {
                "text" => {
                    if let Some(t) = b.get("text").and_then(Value::as_str) {
                        if !t.trim().is_empty() {
                            blocks.push(Block::Text(t.to_string()));
                        }
                    }
                }
                "tool_use" | "server_tool_use" | "mcp_tool_use" => {
                    let name = b
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("tool")
                        .to_string();
                    let input = b.get("input").cloned().unwrap_or(Value::Null);
                    if let Some(id) = b.get("id").and_then(Value::as_str) {
                        self.calls.insert(
                            id.to_string(),
                            (at, blocks.len(), name.clone(), input.clone()),
                        );
                    }
                    blocks.push(Block::ToolCall {
                        name,
                        input: input.to_string(),
                    });
                }
                k if k.ends_with("_tool_result") => results.push(b.clone()),
                "image" => blocks.push(Block::Image {
                    mime: media_type(&b),
                    name: None,
                    data: None,
                }),
                // `thinking`, `redacted_thinking` and kinds this reader
                // doesn't know.
                _ => {}
            }
        }
        if !blocks.is_empty() {
            self.entries.push(Entry {
                who: Who::Assistant,
                time,
                blocks,
            });
        }
        for r in results {
            self.result(&r);
        }
    }

    fn user(&mut self, v: &Value, time: Option<i64>) {
        let mut blocks = Vec::new();
        let mut results = Vec::new();
        for b in blocks_of(v) {
            match b.get("type").and_then(Value::as_str).unwrap_or_default() {
                "text" => {
                    if let Some(t) = b.get("text").and_then(Value::as_str) {
                        if !t.trim().is_empty() && !injected(t) {
                            blocks.push(Block::Text(t.to_string()));
                        }
                    }
                }
                "tool_result" => results.push(b.clone()),
                "image" => blocks.push(Block::Image {
                    mime: media_type(&b),
                    name: None,
                    data: None,
                }),
                "document" => blocks.push(Block::Image {
                    mime: media_type(&b),
                    name: b.get("title").and_then(Value::as_str).map(str::to_string),
                    data: None,
                }),
                _ => {}
            }
        }
        // Results first: they answer the turn before this prompt.
        for r in results {
            self.result(&r);
        }
        if !blocks.is_empty() {
            self.entries.push(Entry {
                who: Who::User,
                time,
                blocks,
            });
        }
    }

    /// A tool's result, after its call (a sub-agent's as one block).
    fn result(&mut self, b: &Value) {
        let id = b
            .get("tool_use_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let error = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
        let output = result_text(b.get("content"));
        let Some((e, at, name, input)) = self.calls.remove(id) else {
            // A result whose call isn't on the chain: kept with the latest
            // answer.
            let block = Block::ToolResult {
                name: None,
                output,
                error,
            };
            match self.entries.last_mut() {
                Some(last) if last.who == Who::Assistant => last.blocks.push(block),
                _ => self.entries.push(Entry {
                    who: Who::Assistant,
                    time: None,
                    blocks: vec![block],
                }),
            }
            return;
        };
        let blocks = &mut self.entries[e].blocks;
        if SUBAGENT_TOOLS.contains(&name.as_str()) && !error {
            let task = ["description", "prompt"]
                .iter()
                .find_map(|k| input.get(*k).and_then(Value::as_str))
                .map(str::to_string)
                .unwrap_or_else(|| input.to_string());
            blocks[at] = Block::SubAgent {
                task,
                result: output,
            };
            return;
        }
        blocks.insert(
            at + 1,
            Block::ToolResult {
                name: Some(name),
                output,
                error,
            },
        );
        for (e2, b2, ..) in self.calls.values_mut() {
            if *e2 == e && *b2 > at {
                *b2 += 1;
            }
        }
    }
}
