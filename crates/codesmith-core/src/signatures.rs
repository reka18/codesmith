//! The signature check at the end of `codesmith run` (D72 in
//! `DECISIONLOG.md`): warn when the run made commits whose signature kind
//! (GPG, SSH, X.509 or none) differs from your recent commits in the
//! repository. A worker that couldn't sign the way its brief said once
//! signed with another key and pushed, and nothing said so.
//!
//! - **What the run made.** [`start`] records every ref and worktree;
//!   [`Snapshot::finish`] lists the commits reachable at the end from the
//!   branches, remote-tracking branches and tags, and from the `HEAD` of
//!   the run's own worktrees, that weren't reachable from anything at the
//!   start, nor from another worktree (at most [`MAX_NEW`], newest first).
//!   The run's worktrees are the one its folder is in and any it made
//!   inside its folder ([`runs_worktrees`]); a commit another worktree's
//!   `HEAD` or checked-out branch reaches belongs to that worktree
//!   ([`others`]), so a session working in another worktree of the same
//!   repository at the same time isn't taken for this run. Of those
//!   commits, one counts as the run's when its committer date is no
//!   earlier than the run's start (less [`SLACK_SECS`]), its committer
//!   email is one of git's configured identities in the repository, and
//!   its committer isn't GitHub's web-flow. So commits a fetch or a pull
//!   brings in, made by someone else or before the run, don't count, and
//!   a merge or rebase the run makes does.
//! - **The baseline.** Of the newest [`BASELINE_SCAN`] commits reachable
//!   from those refs at the start, the first [`BASELINE_USE`] committed by
//!   the same identities (GitHub's web-flow never counts: a merge made on
//!   github.com is signed by GitHub with GPG). A kind held by more than
//!   half of them, with at least [`BASELINE_MIN`], is the baseline;
//!   otherwise there's no baseline and no warning. It isn't only the
//!   first-parent history of `HEAD`, because a repository merged with
//!   squash merges on github.com has only GitHub's commits there.
//! - **The kind** comes from the commit's `gpgsig` (or `gpgsig-sha256`)
//!   header, by its armour. Nothing is verified: verifying runs gpg or
//!   ssh, is slow, and fails where the keys aren't reachable.
//!
//! Every git command comes from [`crate::git::command`], so nothing in the
//! repository's config or hooks runs, with `--no-replace-objects` so a
//! replace ref can't show another commit in place of the real one, and
//! with every transport refused so a partial clone never fetches. They
//! run on the host, not in the agent's sandbox, and only read. The whole
//! check is a handful of commands, each stopped at the check's deadline;
//! a commit's header is read a line at a time, so no record is kept
//! whole.

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// The most new commits examined; the warning says when there were more.
pub const MAX_NEW: usize = 200;
/// How many of the newest commits before the run are read for the
/// baseline.
pub const BASELINE_SCAN: usize = 300;
/// How many of those (yours, not GitHub's) make the baseline.
pub const BASELINE_USE: usize = 20;
/// The fewest usable commits that make a baseline.
pub const BASELINE_MIN: usize = 3;
/// A commit dated this much before the run's start still counts as the
/// run's (a clock stepped back).
pub const SLACK_SECS: i64 = 5;
/// How many short ids of each kind the warning names.
const NAMED: usize = 3;
/// How many refs the warning names.
const NAMED_REFS: usize = 3;
/// The committer of merges made on github.com.
const WEB_FLOW: &str = "noreply@github.com";
/// How long recording the refs may take.
pub const START_DEADLINE: Duration = Duration::from_secs(10);
/// How long the check at the end may take.
pub const FINISH_DEADLINE: Duration = Duration::from_secs(20);

/// A commit's kind of signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Gpg,
    Ssh,
    X509,
    /// A signature in an armour git doesn't make.
    Other,
    Unsigned,
}

impl Kind {
    /// The name used in JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Gpg => "gpg",
            Kind::Ssh => "ssh",
            Kind::X509 => "x509",
            Kind::Other => "other",
            Kind::Unsigned => "unsigned",
        }
    }

    /// The name a person reads.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Gpg => "GPG",
            Kind::Ssh => "SSH",
            Kind::X509 => "X.509",
            Kind::Other => "an unknown signature",
            Kind::Unsigned => "unsigned",
        }
    }

    /// The kind a `gpgsig` header's first line (its armour) names.
    pub fn of_armour(first_line: &[u8]) -> Kind {
        const ARMOURS: &[(&[u8], Kind)] = &[
            (b"-----BEGIN PGP SIGNATURE-----", Kind::Gpg),
            (b"-----BEGIN PGP MESSAGE-----", Kind::Gpg),
            (b"-----BEGIN SSH SIGNATURE-----", Kind::Ssh),
            (b"-----BEGIN SIGNED MESSAGE-----", Kind::X509),
        ];
        ARMOURS
            .iter()
            .find(|(a, _)| first_line.starts_with(a))
            .map_or(Kind::Other, |(_, k)| *k)
    }
}

/// What the check needs of one commit, from its raw object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// The full object id.
    pub id: String,
    pub kind: Kind,
    /// The committer's email, lowercased; `None` when the line is missing
    /// or malformed.
    pub email: Option<String>,
    /// The committer date, seconds since the epoch.
    pub time: Option<i64>,
}

/// The longest header line read; the rest of a longer one is dropped. A
/// header can be any size (a `mergetag` carries a whole signed tag, message
/// and all), so it's read line by line, never kept whole.
const MAX_LINE: usize = 4096;

/// What a commit's header says, read a line at a time: its first `gpgsig`
/// (or `gpgsig-sha256`) field's armour and its first `committer` line. The
/// header ends at the first empty line; nothing after it is read.
#[derive(Debug, Default)]
struct Scan {
    kind: Option<Kind>,
    committer: Option<(Option<String>, Option<i64>)>,
    done: bool,
}

impl Scan {
    /// One header line, without its line feed.
    fn line(&mut self, l: &[u8]) {
        if self.done {
            return;
        }
        if l.is_empty() {
            self.done = true;
            return;
        }
        if self.kind.is_none() {
            for field in [&b"gpgsig "[..], b"gpgsig-sha256 "] {
                if let Some(v) = l.strip_prefix(field) {
                    self.kind = Some(Kind::of_armour(v));
                }
            }
        }
        if self.committer.is_none() {
            if let Some(v) = l.strip_prefix(b"committer ") {
                self.committer = Some(ident(v));
            }
        }
    }

    fn of(raw: &[u8]) -> Scan {
        let mut s = Scan::default();
        for l in raw.split(|b| *b == b'\n') {
            s.line(l);
            if s.done {
                break;
            }
        }
        s
    }

    fn commit(self, id: &str) -> Commit {
        let (email, time) = self.committer.unwrap_or_default();
        Commit {
            id: id.to_string(),
            kind: self.kind.unwrap_or(Kind::Unsigned),
            email,
            time,
        }
    }
}

/// A raw commit object's signature kind, from its header alone: the first
/// `gpgsig` or `gpgsig-sha256` field, by its armour. A line in the message
/// that looks like a header is never read.
pub fn classify(raw: &[u8]) -> Kind {
    Scan::of(raw).kind.unwrap_or(Kind::Unsigned)
}

/// The email and date of an ident (`Name <email> 1700000000 +0000`).
fn ident(s: &[u8]) -> (Option<String>, Option<i64>) {
    let Some(open) = s.iter().position(|b| *b == b'<') else {
        return (None, None);
    };
    let Some(len) = s[open + 1..].iter().position(|b| *b == b'>') else {
        return (None, None);
    };
    let email = String::from_utf8_lossy(&s[open + 1..open + 1 + len])
        .trim()
        .to_lowercase();
    let rest = String::from_utf8_lossy(&s[open + 2 + len..]);
    let time = rest
        .split_whitespace()
        .next()
        .and_then(|t| t.parse::<i64>().ok());
    ((!email.is_empty()).then_some(email), time)
}

/// [`Commit`] from an object id and its raw object.
pub fn parse(id: &str, raw: &[u8]) -> Commit {
    Scan::of(raw).commit(id)
}

/// Whether GitHub's web-flow committed it.
fn web_flow(c: &Commit) -> bool {
    c.email.as_deref() == Some(WEB_FLOW)
}

/// Whether `c` is one of yours: no identity is known, its committer
/// can't be read, or it's one of `ids`.
fn yours(c: &Commit, ids: &BTreeSet<String>) -> bool {
    ids.is_empty() || c.email.as_ref().is_none_or(|e| ids.contains(e))
}

/// The baseline kind: of the commits before the run (newest first), the
/// first [`BASELINE_USE`] that are yours and not GitHub's, a kind more
/// than half of them have, if there are at least [`BASELINE_MIN`].
pub fn baseline(before: &[Commit], ids: &BTreeSet<String>) -> Option<Kind> {
    let usable: Vec<Kind> = before
        .iter()
        .filter(|c| !web_flow(c) && yours(c, ids))
        .take(BASELINE_USE)
        .map(|c| c.kind)
        .collect();
    if usable.len() < BASELINE_MIN {
        return None;
    }
    let mut counts: BTreeMap<Kind, usize> = BTreeMap::new();
    for k in &usable {
        *counts.entry(*k).or_default() += 1;
    }
    counts
        .into_iter()
        .find(|(_, n)| n * 2 > usable.len())
        .map(|(k, _)| k)
}

/// Whether a new commit is the run's: dated in the run, yours, and not
/// GitHub's.
pub fn made_in_run(c: &Commit, ids: &BTreeSet<String>, started: i64) -> bool {
    !web_flow(c) && yours(c, ids) && c.time.is_none_or(|t| t >= started - SLACK_SECS)
}

/// A commit the warning names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flagged {
    pub id: String,
    pub kind: Kind,
}

/// The run's commits that are signed differently from the baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    /// The kind your recent commits have.
    pub baseline: Kind,
    /// The run's commits of another kind, newest first.
    pub commits: Vec<Flagged>,
    /// Refs (full names, or `HEAD` for a detached worktree) whose new tip
    /// is one of them.
    pub refs: Vec<String>,
    /// How many new commits were examined.
    pub checked: usize,
    /// There were more new commits than [`MAX_NEW`].
    pub capped: bool,
}

/// The warning, given the commits before the run (for the baseline), the
/// new ones (newest first, at most [`MAX_NEW`]) and who you are.
pub fn judge(
    before: &[Commit],
    new: &[Commit],
    ids: &BTreeSet<String>,
    started: i64,
    capped: bool,
) -> Option<Mismatch> {
    let ours: Vec<&Commit> = new
        .iter()
        .filter(|c| made_in_run(c, ids, started))
        .collect();
    if ours.is_empty() {
        return None;
    }
    let base = baseline(before, ids)?;
    let commits: Vec<Flagged> = ours
        .into_iter()
        .filter(|c| c.kind != base)
        .map(|c| Flagged {
            id: c.id.clone(),
            kind: c.kind,
        })
        .collect();
    (!commits.is_empty()).then(|| Mismatch {
        baseline: base,
        commits,
        refs: Vec::new(),
        checked: new.len(),
        capped,
    })
}

/// A ref's name as a person reads it.
fn short_ref(r: &str) -> &str {
    r.strip_prefix("refs/heads/")
        .or_else(|| r.strip_prefix("refs/remotes/"))
        .unwrap_or(r)
}

/// `s` with every control character (line breaks included) and every
/// character that reorders or hides text ([`crate::unicode::format_char`])
/// written as a visible escape.
pub fn visible(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if (c as u32) < 0x100 && c.is_control() {
            out.push_str(&format!("\\x{:02x}", c as u32));
        } else if c.is_control() || crate::unicode::format_char(c) {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// A commit's short id.
fn short(id: &str) -> &str {
    &id[..id.len().min(7)]
}

impl Mismatch {
    /// The warning's text, safe for a terminal: ids are hex, and ref
    /// names have every control and reordering character escaped.
    pub fn message(&self) -> String {
        let mut kinds: BTreeMap<Kind, Vec<&str>> = BTreeMap::new();
        for c in &self.commits {
            kinds.entry(c.kind).or_default().push(short(&c.id));
        }
        let groups: Vec<String> = kinds
            .iter()
            .map(|(k, ids)| {
                let mut s = ids[..ids.len().min(NAMED)].join(", ");
                if ids.len() > NAMED {
                    s.push_str(&format!(" and {} more", ids.len() - NAMED));
                }
                format!("{}: {s}", k.label())
            })
            .collect();
        let mut m = format!(
            "commits from this run aren't signed like your recent commits in this \
             repository ({}): {}",
            self.baseline.label(),
            groups.join("; ")
        );
        if !self.refs.is_empty() {
            let names: Vec<String> = self
                .refs
                .iter()
                .take(NAMED_REFS)
                .map(|r| visible(short_ref(r)))
                .collect();
            m.push_str(&format!(" (at {}", names.join(", ")));
            if self.refs.len() > NAMED_REFS {
                m.push_str(&format!(" and {} more", self.refs.len() - NAMED_REFS));
            }
            m.push(')');
        }
        m.push_str(
            ". Check git's signing setup (gpg.format, user.signingKey, commit.gpgSign) \
             before they're merged.",
        );
        if self.capped {
            m.push_str(&format!(
                " Only the newest {} new commits were checked.",
                self.checked
            ));
        }
        m
    }

    /// The machine-readable form: `{"type": "warning", "kind":
    /// "signature_mismatch", ...}`, the fields a JSON event and a usage
    /// log line share.
    pub fn json(&self) -> Value {
        json!({
            "type": "warning",
            "kind": "signature_mismatch",
            "message": self.message(),
            "baseline": self.baseline.as_str(),
            "commits": self.commits.iter().map(|c| json!({
                "id": c.id,
                "signature": c.kind.as_str(),
            })).collect::<Vec<_>>(),
            "refs": self.refs,
            "checked": self.checked,
            "capped": self.capped,
        })
    }
}

// --- Running git -------------------------------------------------------

/// A hardened git command in `dir` that also ignores replace refs and
/// never reaches a remote. In a partial clone git fetches a missing object
/// from the promisor remote the repository names (an old tip deleted and
/// pruned during the run is one), which would be network access and a
/// write from a check that only reads: `GIT_NO_LAZY_FETCH` stops that
/// (git 2.45 and later), and with no transport allowed an older git's
/// fetch fails before it connects or starts anything.
fn git(dir: &Path) -> Command {
    let mut c = crate::git::command(dir);
    c.env("GIT_NO_LAZY_FETCH", "1").arg("--no-replace-objects");
    // `-c` is read after `GIT_CONFIG_COUNT`, so these win over the
    // hardening's `protocol.file.allow=user`, and the fetch git would start
    // inherits them.
    c.args(["-c", "protocol.allow=never"]);
    for p in NO_TRANSPORT {
        c.arg("-c").arg(format!("protocol.{p}.allow=never"));
    }
    c
}

/// Git's own transports, each refused by name too (a user's
/// `protocol.<name>.allow` would win over `protocol.allow`).
const NO_TRANSPORT: &[&str] = &["file", "git", "ssh", "http", "https", "ext"];

/// Run `c` with `input` on its stdin, reading its stdout with `read`;
/// `None` when it can't start or isn't done by `deadline` (it's killed).
/// Its stderr is dropped: git's warnings may quote names a repository
/// chose.
fn run<R: Send + 'static>(
    mut c: Command,
    input: Vec<u8>,
    deadline: Instant,
    read: impl FnOnce(&mut dyn Read) -> R + Send + 'static,
) -> Option<(R, ExitStatus)> {
    c.stdin(if input.is_empty() {
        Stdio::null()
    } else {
        Stdio::piped()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    let mut child = c.spawn().ok()?;
    if let Some(mut w) = child.stdin.take() {
        std::thread::spawn(move || {
            let _ = w.write_all(&input);
        });
    }
    let mut out = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = read(&mut out);
        // Read to the end, so git never blocks on a full pipe.
        let _ = std::io::copy(&mut out, &mut std::io::sink());
        let _ = tx.send(r);
    });
    match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(r) => Some((r, child.wait().ok()?)),
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

/// Run `c` and keep its whole stdout, if it succeeded in time.
fn output(c: Command, input: Vec<u8>, deadline: Instant) -> Option<Vec<u8>> {
    let (out, status) = run(c, input, deadline, |r| {
        let mut v = Vec::new();
        let _ = r.read_to_end(&mut v);
        v
    })?;
    status.success().then_some(out)
}

/// Whether `s` is a full object id (SHA-1 or SHA-256).
fn is_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The refs a new commit is looked for from: branches, remote-tracking
/// branches and tags (not the stash, notes or other bookkeeping).
fn counted(refname: &str) -> bool {
    ["refs/heads/", "refs/remotes/", "refs/tags/"]
        .iter()
        .any(|p| refname.starts_with(p))
}

/// A worktree of the repository at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Worktree {
    /// Its folder, resolved (symlinks followed) when it still exists.
    pub path: PathBuf,
    /// Its `HEAD` commit; `None` when unborn or bare.
    pub head: Option<String>,
    /// The branch checked out there (full name), if any.
    pub branch: Option<String>,
    pub detached: bool,
}

/// The refs and worktrees at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tips {
    /// Every ref that names a commit (a tag, peeled), by full name.
    pub refs: BTreeMap<String, String>,
    pub worktrees: Vec<Worktree>,
}

impl Tips {
    /// Every commit named.
    fn all(&self) -> BTreeSet<&str> {
        self.refs
            .values()
            .map(String::as_str)
            .chain(self.worktrees.iter().filter_map(|w| w.head.as_deref()))
            .collect()
    }

    /// The commits named by refs [`counted`] and worktree `HEAD`s.
    fn counted(&self) -> BTreeSet<&str> {
        self.refs
            .iter()
            .filter(|(r, _)| counted(r))
            .map(|(_, c)| c.as_str())
            .chain(self.worktrees.iter().filter_map(|w| w.head.as_deref()))
            .collect()
    }
}

/// `path`, resolved when it exists.
fn resolved(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Of `worktrees`, the one the run's folder `here` is in: the deepest that
/// contains it (a worktree in `.worktrees/` lies inside the main one).
fn home(here: &Path, worktrees: &[Worktree]) -> Option<usize> {
    worktrees
        .iter()
        .enumerate()
        .filter(|(_, w)| here.starts_with(&w.path))
        .max_by_key(|(_, w)| w.path.components().count())
        .map(|(i, _)| i)
}

/// Which of the worktrees at the end are the run's: the one its folder is
/// in, and any inside its folder that weren't there at the start (one the
/// run made, as `.worktrees/<name>`). Every other worktree is another
/// session's, or the person's own, whatever it holds.
pub fn runs_worktrees(here: &Path, before: &[Worktree], now: &[Worktree]) -> Vec<bool> {
    let home = home(here, now);
    let existed: HashSet<&Path> = before.iter().map(|w| w.path.as_path()).collect();
    now.iter()
        .enumerate()
        .map(|(i, w)| {
            Some(i) == home
                || (w.path.starts_with(here)
                    && w.path != here
                    && !existed.contains(w.path.as_path()))
        })
        .collect()
}

/// The commits that belong to other worktrees: the `HEAD` of every
/// worktree at the end that isn't the run's, and the tip at the end of
/// every branch checked out in a worktree that isn't the run's, at the
/// start or at the end (a session may push and remove its worktree before
/// the run ends). Nothing they reach is the run's.
pub fn others(here: &Path, before: &Tips, now: &Tips) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let ours = runs_worktrees(here, &before.worktrees, &now.worktrees);
    let mut branches: BTreeSet<&str> = BTreeSet::new();
    for (w, ours) in now.worktrees.iter().zip(ours) {
        if !ours {
            out.extend(w.head.clone());
            branches.extend(w.branch.as_deref());
        }
    }
    let start_home = home(here, &before.worktrees);
    for (i, w) in before.worktrees.iter().enumerate() {
        if Some(i) != start_home {
            branches.extend(w.branch.as_deref());
        }
    }
    out.extend(
        branches
            .into_iter()
            .filter_map(|b| now.refs.get(b))
            .cloned(),
    );
    out
}

/// `git for-each-ref` output in [`FOR_EACH_REF`]'s format: the refs that
/// name a commit (a tag peeled once), by name.
pub fn parse_refs(out: &[u8]) -> BTreeMap<String, String> {
    let mut refs = BTreeMap::new();
    for rec in out.split(|b| *b == 0) {
        let rec = String::from_utf8_lossy(rec);
        let rec = rec.strip_prefix('\n').unwrap_or(&rec);
        let mut f = rec.splitn(5, ' ');
        let (Some(ty), Some(oid), Some(pty), Some(poid), Some(name)) =
            (f.next(), f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        let commit = match (ty, pty) {
            ("commit", _) => oid,
            ("tag", "commit") => poid,
            _ => continue,
        };
        if is_oid(commit) && !name.is_empty() {
            refs.insert(name.to_string(), commit.to_string());
        }
    }
    refs
}

const FOR_EACH_REF: &str =
    "--format=%(objecttype) %(objectname) %(*objecttype) %(*objectname) %(refname)%00";

/// `git worktree list --porcelain` output, with `-z` (fields end in NUL)
/// or without (fields end in a line feed): each worktree's folder, `HEAD`,
/// branch and whether it's detached. Only a well-formed `HEAD <id>` counts;
/// an unborn `HEAD` (all zeros) is none. Folders are as git gives them.
pub fn parse_worktrees(out: &[u8]) -> Vec<Worktree> {
    let sep = if out.contains(&0) { 0 } else { b'\n' };
    let mut all = Vec::new();
    let mut cur: Option<Worktree> = None;
    for field in out.split(|b| *b == sep) {
        if let Some(p) = field.strip_prefix(b"worktree ") {
            all.extend(cur.take());
            cur = Some(Worktree {
                path: path_of(p),
                ..Worktree::default()
            });
        } else if field.is_empty() {
            all.extend(cur.take());
        } else if let Some(w) = cur.as_mut() {
            let f = String::from_utf8_lossy(field);
            if let Some(h) = f.strip_prefix("HEAD ") {
                if is_oid(h) && h.bytes().any(|b| b != b'0') {
                    w.head = Some(h.to_string());
                }
            } else if let Some(b) = f.strip_prefix("branch ") {
                w.branch = Some(b.to_string());
            } else if f == "detached" {
                w.detached = true;
            }
        }
    }
    all.extend(cur);
    all
}

#[cfg(unix)]
fn path_of(b: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(b))
}

#[cfg(not(unix))]
fn path_of(b: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(b).into_owned())
}

/// Read the refs and worktrees; `None` outside a repository.
fn tips(dir: &Path, deadline: Instant) -> Option<Tips> {
    let mut c = git(dir);
    c.args(["for-each-ref", FOR_EACH_REF]);
    let refs = parse_refs(&output(c, Vec::new(), deadline)?);
    // `-z` (git 2.36 and later) keeps a folder with a line feed in its
    // name whole; an older git refuses it, and gets the plain form.
    let list = |z: bool| {
        let mut c = git(dir);
        c.args(["worktree", "list", "--porcelain"]);
        if z {
            c.arg("-z");
        }
        output(c, Vec::new(), deadline)
    };
    let mut worktrees = list(true)
        .or_else(|| list(false))
        .map(|o| parse_worktrees(&o))
        .unwrap_or_default();
    for w in &mut worktrees {
        w.path = resolved(&w.path);
    }
    Some(Tips { refs, worktrees })
}

/// Records of `git rev-list --header`: each commit's id line and raw
/// object (its message indented), NUL-terminated. Each is read a line at a
/// time and only its header is looked at, so a record of any size takes
/// at most [`MAX_LINE`] bytes; a record cut off at the end is dropped.
pub fn read_records(r: &mut dyn Read) -> Vec<Commit> {
    let mut r = BufReader::new(r);
    let mut out = Vec::new();
    let mut rec = Record::default();
    loop {
        let buf = match r.fill_buf() {
            Ok(b) if !b.is_empty() => b,
            _ => break,
        };
        let (chunk, end) = match buf.iter().position(|b| *b == 0) {
            Some(i) => (&buf[..i], Some(i + 1)),
            None => (buf, None),
        };
        rec.feed(chunk);
        let used = end.unwrap_or(buf.len());
        if end.is_some() {
            if let Some(c) = std::mem::take(&mut rec).finish() {
                out.push(c);
            }
        }
        r.consume(used);
    }
    out
}

/// One `rev-list --header` record as it's read: `<id>\n<raw commit>`.
#[derive(Debug, Default)]
struct Record {
    id: Option<Vec<u8>>,
    /// The line being read, at most [`MAX_LINE`] bytes of it.
    line: Vec<u8>,
    scan: Scan,
}

impl Record {
    fn feed(&mut self, mut data: &[u8]) {
        while !data.is_empty() && !self.scan.done {
            let (part, rest) = match data.iter().position(|b| *b == b'\n') {
                Some(i) => (&data[..i], Some(&data[i + 1..])),
                None => (data, None),
            };
            let room = MAX_LINE.saturating_sub(self.line.len());
            self.line.extend_from_slice(&part[..part.len().min(room)]);
            match rest {
                Some(rest) => {
                    self.end_line();
                    data = rest;
                }
                None => break,
            }
        }
    }

    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        if self.id.is_none() {
            self.id = Some(line);
        } else {
            self.scan.line(&line);
        }
    }

    fn finish(mut self) -> Option<Commit> {
        if !self.line.is_empty() {
            self.end_line();
        }
        let id = String::from_utf8(self.id?).ok()?;
        is_oid(&id).then(|| self.scan.commit(&id))
    }
}

/// The commits `include` reaches and `exclude` doesn't, newest first, at
/// most `max`. If git refuses an id (an object deleted since), the ids it
/// still has are tried once more.
fn rev_list(
    dir: &Path,
    include: &BTreeSet<&str>,
    exclude: &BTreeSet<&str>,
    max: usize,
    deadline: Instant,
) -> Option<Vec<Commit>> {
    let attempt = |inc: &BTreeSet<&str>, exc: &BTreeSet<&str>| {
        let mut input = String::new();
        for i in inc {
            input.push_str(i);
            input.push('\n');
        }
        for e in exc {
            input.push('^');
            input.push_str(e);
            input.push('\n');
        }
        let mut c = git(dir);
        c.args(["rev-list", "--header", "--stdin"])
            .arg(format!("--max-count={max}"));
        let (commits, status) = run(c, input.into_bytes(), deadline, read_records)?;
        status.success().then_some(commits)
    };
    if include.is_empty() {
        return Some(Vec::new());
    }
    if let Some(c) = attempt(include, exclude) {
        return Some(c);
    }
    let have = existing(dir, include.iter().chain(exclude).copied(), deadline)?;
    let inc: BTreeSet<&str> = include
        .iter()
        .filter(|i| have.contains(**i))
        .copied()
        .collect();
    let exc: BTreeSet<&str> = exclude
        .iter()
        .filter(|e| have.contains(**e))
        .copied()
        .collect();
    if inc.is_empty() {
        return Some(Vec::new());
    }
    attempt(&inc, &exc)
}

/// Which of `ids` name a commit the repository has.
fn existing<'a>(
    dir: &Path,
    ids: impl Iterator<Item = &'a str>,
    deadline: Instant,
) -> Option<HashSet<String>> {
    let mut input = String::new();
    for i in ids {
        input.push_str(i);
        input.push('\n');
    }
    let mut c = git(dir);
    c.args(["cat-file", "--batch-check=%(objectname) %(objecttype)"]);
    let out = output(c, input.into_bytes(), deadline)?;
    Some(
        String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| l.strip_suffix(" commit"))
            .map(str::to_string)
            .collect(),
    )
}

/// The committer emails git is configured with here: `git var`'s, and a
/// `user.email` or `committer.email` set through `GIT_CONFIG_COUNT` in
/// this process's environment (which the agent's commands inherit but
/// CodeSmith's own git ignores).
fn identities(dir: &Path, deadline: Instant) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    let mut c = git(dir);
    c.args(["var", "GIT_COMMITTER_IDENT"]);
    if let Some(out) = output(c, Vec::new(), deadline) {
        if let (Some(e), _) = ident(&out) {
            ids.insert(e);
        }
    }
    ids.extend(env_identities(|k| std::env::var(k).ok()));
    ids
}

/// `user.email` and `committer.email` from `GIT_CONFIG_COUNT` variables.
pub fn env_identities(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let n: usize = var("GIT_CONFIG_COUNT")
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or(0);
    (0..n.min(1000))
        .filter_map(|i| {
            let k = var(&format!("GIT_CONFIG_KEY_{i}"))?.to_lowercase();
            let v = var(&format!("GIT_CONFIG_VALUE_{i}"))?;
            matches!(k.as_str(), "user.email" | "committer.email")
                .then(|| v.trim().to_lowercase())
                .filter(|v| !v.is_empty())
        })
        .collect()
}

/// The repository's state when a run starts.
#[derive(Debug, Clone)]
pub struct Snapshot {
    dir: PathBuf,
    /// `dir`, resolved, to tell the run's worktrees from others.
    here: PathBuf,
    /// The run's start, seconds since the epoch.
    pub started: i64,
    pub tips: Tips,
}

/// Record the refs in `dir` as a run starts; `None` outside a repository
/// (or when git can't be run).
pub fn start(dir: &Path) -> Option<Snapshot> {
    let started = chrono::Utc::now().timestamp();
    let tips = tips(dir, Instant::now() + START_DEADLINE)?;
    Some(Snapshot {
        dir: dir.to_path_buf(),
        here: resolved(dir),
        started,
        tips,
    })
}

impl Snapshot {
    /// The warning for the run's commits, if any is signed unlike your
    /// recent ones. Anything that fails or runs out of time gives none.
    pub fn finish(&self) -> Option<Mismatch> {
        self.finish_with(identities)
    }

    /// [`Snapshot::finish`] with `who` giving git's configured identities.
    fn finish_with(
        &self,
        who: impl FnOnce(&Path, Instant) -> BTreeSet<String>,
    ) -> Option<Mismatch> {
        let deadline = Instant::now() + FINISH_DEADLINE;
        let now = tips(&self.dir, deadline)?;
        let ours = runs_worktrees(&self.here, &self.tips.worktrees, &now.worktrees);
        let others = others(&self.here, &self.tips, &now);
        // Not new: what was there at the start, and what other worktrees
        // reach.
        let mut old = self.tips.all();
        old.extend(others.iter().map(String::as_str));
        let fresh: BTreeSet<&str> = now
            .refs
            .iter()
            .filter(|(r, _)| counted(r))
            .map(|(_, c)| c.as_str())
            .chain(
                now.worktrees
                    .iter()
                    .zip(&ours)
                    .filter(|(_, o)| **o)
                    .filter_map(|(w, _)| w.head.as_deref()),
            )
            .filter(|c| !old.contains(c))
            .collect();
        if fresh.is_empty() {
            return None;
        }
        let mut new = rev_list(&self.dir, &fresh, &old, MAX_NEW + 1, deadline)?;
        let capped = new.len() > MAX_NEW;
        new.truncate(MAX_NEW);
        let ids = who(&self.dir, deadline);
        if !new.iter().any(|c| made_in_run(c, &ids, self.started)) {
            return None;
        }
        let before = rev_list(
            &self.dir,
            &self.tips.counted(),
            &BTreeSet::new(),
            BASELINE_SCAN,
            deadline,
        )?;
        let mut m = judge(&before, &new, &ids, self.started, capped)?;
        let flagged: BTreeSet<&str> = m.commits.iter().map(|c| c.id.as_str()).collect();
        m.refs = now
            .refs
            .iter()
            .filter(|(r, c)| counted(r) && flagged.contains(c.as_str()))
            .map(|(r, _)| r.clone())
            .chain(
                now.worktrees
                    .iter()
                    .zip(&ours)
                    .filter(|(w, o)| {
                        **o && w.detached && w.head.as_deref().is_some_and(|h| flagged.contains(h))
                    })
                    .map(|_| "HEAD".to_string()),
            )
            .collect();
        m.refs.dedup();
        Some(m)
    }
}

#[cfg(test)]
#[path = "signatures_tests.rs"]
mod tests;
