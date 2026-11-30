//! The signature check at the end of `codesmith run` (D72 in
//! `DECISIONLOG.md`): warn when the run made commits signed unlike what's
//! expected of you in the repository, by kind (GPG, SSH, X.509 or none) or
//! by key. A worker that couldn't sign the way its brief said once signed
//! with another key and pushed, and nothing said so.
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
//!   commits, one counts as the run's when its committer email is one of
//!   git's configured identities in the repository, its committer isn't
//!   GitHub's web-flow, and either its committer date is no earlier than
//!   the run's start (less [`SLACK_SECS`]) or, at the end, a local branch
//!   or the run's own worktree `HEAD` reaches it and no remote-tracking
//!   branch does (a rebase or filter that kept the old dates). So commits
//!   a fetch or a pull brings in, made by someone else or before the run,
//!   don't count, and a merge, rebase or rewrite the run makes does,
//!   unless the run also pushed the rewritten commits.
//! - **What's expected** ([`judge`]). The kind comes from git's config as
//!   the run starts ([`SigningConfig`]: `commit.gpgSign` and `gpg.format`,
//!   the files and the `GIT_CONFIG_COUNT` and `GIT_CONFIG_PARAMETERS`
//!   variables the hardened git ignores); only when the config doesn't set
//!   `commit.gpgSign` does it come from your recent commits: of the newest
//!   [`BASELINE_SCAN`] commits reachable at the start, the first
//!   [`BASELINE_USE`] committed by the same identities (never GitHub's
//!   web-flow), a kind more than half of them have, with at least
//!   [`BASELINE_MIN`]. The key is `user.signingKey` when it can be
//!   compared without running gpg or ssh ([`SigningConfig::key`]);
//!   otherwise a key in none of those recent commits of yours and not
//!   remembered from before ([`Store`]) gets one notice and is remembered.
//! - **The kind and key** come from the commit's `gpgsig` (or
//!   `gpgsig-sha256`) header: the kind by its armour, the key from the
//!   OpenPGP issuer subpackets or the SSH signature's public key
//!   ([`signer`]). Nothing is verified: verifying runs gpg or ssh, is
//!   slow, and fails where the keys aren't reachable.
//!
//! Every git command comes from [`crate::git::command`], so nothing in the
//! repository's config or hooks runs, with `--no-replace-objects` so a
//! replace ref can't show another commit in place of the real one, and
//! with every transport refused so a partial clone never fetches. They
//! run on the host, not in the agent's sandbox, and only read. The whole
//! check is a handful of commands, each stopped at the check's deadline;
//! a commit's header is read a line at a time, so no record is kept
//! whole.

use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD_NO_PAD};
use base64::engine::DecodePaddingMode;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The most new commits examined; the warning says when there were more.
pub const MAX_NEW: usize = 200;
/// How many of the newest commits before the run are read for the
/// baseline.
pub const BASELINE_SCAN: usize = 300;
/// How many of those (yours, not GitHub's) make the baseline, and whose
/// keys are known.
pub const BASELINE_USE: usize = 20;
/// The fewest usable commits that make a baseline.
pub const BASELINE_MIN: usize = 3;
/// A commit dated this much before the run's start still counts as the
/// run's (a clock stepped back).
pub const SLACK_SECS: i64 = 5;
/// The most of a signature field kept; a longer one names no key.
pub const MAX_SIG: usize = 64 * 1024;
/// The most keys remembered per repository; the least recently seen go
/// first.
pub const MAX_KEYS: usize = 64;
/// The largest store file read; a larger one is taken as empty.
const MAX_STORE_BYTES: u64 = 64 * 1024;
/// The largest key file read for `user.signingKey`.
const MAX_KEY_FILE: u64 = 16 * 1024;
/// How many OpenPGP packets are looked through for the signature.
const MAX_PACKETS: usize = 8;
/// How many subpackets of an area are looked through.
const MAX_SUBPACKETS: usize = 256;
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

// --- Keys --------------------------------------------------------------

/// The key a signature names, read from the signature itself.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    /// An OpenPGP key's fingerprint: version 4 is 20 bytes, 5 and 6 are 32.
    PgpFingerprint { version: u8, bytes: Vec<u8> },
    /// An OpenPGP key id, when the signature names no fingerprint.
    PgpId([u8; 8]),
    /// An SSH public key's SHA-256 fingerprint as `ssh-keygen -l` writes
    /// it (`SHA256:` and unpadded base64).
    Ssh(String),
}

impl Key {
    /// The kind of signature this key makes.
    pub fn kind(&self) -> Kind {
        match self {
            Key::Ssh(_) => Kind::Ssh,
            _ => Kind::Gpg,
        }
    }

    /// An OpenPGP key's 64-bit id: the low 64 bits of a version 4
    /// fingerprint, the high 64 bits of a version 5 or 6 one.
    fn id64(&self) -> Option<[u8; 8]> {
        match self {
            Key::PgpFingerprint { version, bytes } => {
                let b = if *version == 4 {
                    bytes.get(bytes.len().checked_sub(8)?..)?
                } else {
                    bytes.get(..8)?
                };
                b.try_into().ok()
            }
            Key::PgpId(id) => Some(*id),
            Key::Ssh(_) => None,
        }
    }

    /// Whether `self` and `other` are the same key: two fingerprints are
    /// compared whole, a key id with the id of the other. `None` when it
    /// can't be told.
    pub fn same(&self, other: &Key) -> Option<bool> {
        match (self, other) {
            (Key::Ssh(a), Key::Ssh(b)) => Some(a == b),
            (Key::Ssh(_), _) | (_, Key::Ssh(_)) => Some(false),
            (Key::PgpFingerprint { bytes: a, .. }, Key::PgpFingerprint { bytes: b, .. }) => {
                Some(a == b)
            }
            _ => Some(self.id64()? == other.id64()?),
        }
    }

    /// The name a person reads (and JSON carries): an OpenPGP fingerprint
    /// or key id in upper-case hex, an SSH key's `SHA256:` fingerprint.
    pub fn name(&self) -> String {
        match self {
            Key::PgpFingerprint { bytes, .. } => hex(bytes),
            Key::PgpId(id) => hex(id),
            Key::Ssh(s) => s.clone(),
        }
    }

    /// The form kept in the store.
    fn stored(&self) -> String {
        match self {
            Key::PgpFingerprint { version, bytes } => format!("pgp{version}:{}", hex(bytes)),
            Key::PgpId(id) => format!("pgpid:{}", hex(id)),
            Key::Ssh(s) => format!("ssh:{s}"),
        }
    }

    /// [`Key::stored`] read back; `None` for anything else.
    fn from_stored(s: &str) -> Option<Key> {
        if let Some(fp) = s.strip_prefix("ssh:") {
            return ssh_fingerprint_ok(fp).then(|| Key::Ssh(fp.to_string()));
        }
        if let Some(id) = s.strip_prefix("pgpid:") {
            return Some(Key::PgpId(unhex(id)?.try_into().ok()?));
        }
        let (v, fp) = s.strip_prefix("pgp")?.split_once(':')?;
        let version: u8 = v.parse().ok()?;
        let bytes = unhex(fp)?;
        matches!((version, bytes.len()), (4, 20) | (5 | 6, 32))
            .then_some(Key::PgpFingerprint { version, bytes })
    }
}

/// Whether `s` is what [`Key::Ssh`] holds.
fn ssh_fingerprint_ok(s: &str) -> bool {
    s.strip_prefix("SHA256:").is_some_and(|b| {
        b.len() == 43
            && b.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    })
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// Base64 as armour carries it: padding optional.
const B64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// The bytes of an ASCII-armoured block (`-----BEGIN ...-----` to
/// `-----END ...-----`): its base64 body, without the armour headers and
/// the checksum line. Lines may end in CR. `None` when there's no END
/// line, the body isn't base64, or it's longer than [`MAX_SIG`].
pub fn dearmour(text: &[u8]) -> Option<Vec<u8>> {
    let mut lines = text.split(|b| *b == b'\n');
    if !lines.next()?.trim_ascii().starts_with(b"-----BEGIN ") {
        return None;
    }
    let mut body = Vec::new();
    let mut headers = true;
    for l in lines {
        let l = l.trim_ascii();
        if l.starts_with(b"-----END ") {
            return B64.decode(&body).ok();
        }
        if headers {
            if l.is_empty() {
                headers = false;
                continue;
            }
            if l.contains(&b':') {
                continue;
            }
            headers = false;
        }
        if l.first() == Some(&b'=') {
            // The checksum.
            continue;
        }
        body.extend(l.iter().filter(|b| !b.is_ascii_whitespace()));
        if body.len() > MAX_SIG {
            return None;
        }
    }
    None
}

fn be32(b: &[u8]) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?) as usize)
}

fn be16(b: &[u8]) -> Option<usize> {
    Some(u16::from_be_bytes(b.get(..2)?.try_into().ok()?) as usize)
}

/// One OpenPGP packet: its tag, its body and what follows. `None` when
/// the header is malformed or the body runs past the end.
fn packet(d: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let h = *d.first()?;
    if h & 0x80 == 0 {
        return None;
    }
    let (tag, len, at): (u8, usize, usize) = if h & 0x40 != 0 {
        let b0 = *d.get(1)? as usize;
        match b0 {
            0..=191 => (h & 0x3f, b0, 2),
            192..=223 => (h & 0x3f, ((b0 - 192) << 8) + *d.get(2)? as usize + 192, 3),
            255 => (h & 0x3f, be32(d.get(2..)?)?, 6),
            // A partial body length: never a signature's.
            _ => return None,
        }
    } else {
        let tag = (h >> 2) & 0x0f;
        match h & 3 {
            0 => (tag, *d.get(1)? as usize, 2),
            1 => (tag, be16(d.get(1..)?)?, 3),
            2 => (tag, be32(d.get(1..)?)?, 5),
            _ => (tag, d.len() - 1, 1),
        }
    };
    let end = at.checked_add(len)?;
    Some((tag, d.get(at..end)?, d.get(end..)?))
}

/// One signature subpacket: its type (without the critical bit), its
/// data and what follows.
fn subpacket(a: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let b0 = *a.first()? as usize;
    let (len, at): (usize, usize) = match b0 {
        0..=191 => (b0, 1),
        192..=254 => (((b0 - 192) << 8) + *a.get(1)? as usize + 192, 2),
        _ => (be32(a.get(1..)?)?, 5),
    };
    let end = at.checked_add(len)?;
    let body = a.get(at..end)?;
    let (ty, data) = body.split_first()?;
    Some((ty & 0x7f, data, a.get(end..)?))
}

/// The issuer a subpacket area names: a fingerprint (type 33) if any,
/// else a key id (type 16). A malformed subpacket ends the area.
fn issuer_in(mut area: &[u8]) -> (Option<Key>, Option<Key>) {
    let (mut fpr, mut id) = (None, None);
    for _ in 0..MAX_SUBPACKETS {
        let Some((ty, data, rest)) = subpacket(area) else {
            break;
        };
        match (ty, data) {
            (33, [4, fp @ ..]) if fp.len() == 20 && fpr.is_none() => {
                fpr = Some(Key::PgpFingerprint {
                    version: 4,
                    bytes: fp.to_vec(),
                });
            }
            (33, [v @ (5 | 6), fp @ ..]) if fp.len() == 32 && fpr.is_none() => {
                fpr = Some(Key::PgpFingerprint {
                    version: *v,
                    bytes: fp.to_vec(),
                });
            }
            (16, d) if d.len() == 8 && id.is_none() => {
                id = d.try_into().ok().map(Key::PgpId);
            }
            _ => {}
        }
        area = rest;
    }
    (fpr, id)
}

/// The key an OpenPGP signature packet's body names.
fn signature_issuer(b: &[u8]) -> Option<Key> {
    match *b.first()? {
        3 => {
            // Version 3: the key id is in the fixed fields.
            if *b.get(1)? != 5 {
                return None;
            }
            Some(Key::PgpId(b.get(7..15)?.try_into().ok()?))
        }
        v @ (4..=6) => {
            let width: usize = if v == 6 { 4 } else { 2 };
            let count = |at: usize| -> Option<usize> {
                if width == 4 {
                    be32(b.get(at..)?)
                } else {
                    be16(b.get(at..)?)
                }
            };
            let n = count(4)?;
            let hashed_end = (4 + width).checked_add(n)?;
            let hashed = b.get(4 + width..hashed_end)?;
            // The unhashed area is read when it's whole.
            let unhashed = count(hashed_end).and_then(|m| {
                let start = hashed_end + width;
                b.get(start..start.checked_add(m)?)
            });
            let (f1, i1) = issuer_in(hashed);
            let (f2, i2) = unhashed.map(issuer_in).unwrap_or_default();
            f1.or(f2).or(i1).or(i2)
        }
        _ => None,
    }
}

/// The issuer of the first signature packet in OpenPGP data (the bytes
/// of a `PGP SIGNATURE` block): its fingerprint subpacket's, else its key
/// id's, from the hashed area first. Nothing is verified.
pub fn pgp_issuer(data: &[u8]) -> Option<Key> {
    let mut rest = data;
    for _ in 0..MAX_PACKETS {
        let (tag, body, next) = packet(rest)?;
        if tag == 2 {
            return signature_issuer(body);
        }
        rest = next;
    }
    None
}

/// An SSH wire-format string: its bytes and what follows.
fn ssh_string(d: &[u8]) -> Option<(&[u8], &[u8])> {
    let n = be32(d)?;
    let end = 4usize.checked_add(n)?;
    Some((d.get(4..end)?, d.get(end..)?))
}

/// The fingerprint of an SSH public key blob, which starts with its type.
fn ssh_blob_key(blob: &[u8]) -> Option<Key> {
    let (ty, _) = ssh_string(blob)?;
    if ty.is_empty() || ty.len() > 64 || !ty.iter().all(u8::is_ascii_graphic) {
        return None;
    }
    let digest = Sha256::digest(blob);
    Some(Key::Ssh(format!(
        "SHA256:{}",
        STANDARD_NO_PAD.encode(digest)
    )))
}

/// The public key of an SSH signature (the bytes of an `SSH SIGNATURE`
/// block, `SSHSIG` and then the key).
pub fn sshsig_key(data: &[u8]) -> Option<Key> {
    let rest = data.strip_prefix(b"SSHSIG")?;
    let (pk, _) = ssh_string(rest.get(4..)?)?;
    ssh_blob_key(pk)
}

/// A public key line (`ssh-ed25519 AAAA... comment`, as in a `.pub` file
/// or after `key::`): its fingerprint, when the blob names the same type.
pub fn ssh_public_key(line: &str) -> Option<Key> {
    let mut f = line.split_ascii_whitespace();
    let ty = f.next()?;
    let blob = B64.decode(f.next()?).ok()?;
    let (inner, _) = ssh_string(&blob)?;
    (inner == ty.as_bytes()).then(|| ssh_blob_key(&blob))?
}

/// The key a signature field names: its kind decides how it's read.
pub fn signer(kind: Kind, field: &[u8]) -> Option<Key> {
    match kind {
        Kind::Gpg => pgp_issuer(&dearmour(field)?),
        Kind::Ssh => sshsig_key(&dearmour(field)?),
        _ => None,
    }
}

// --- Commits -----------------------------------------------------------

/// What the check needs of one commit, from its raw object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// The full object id.
    pub id: String,
    pub kind: Kind,
    /// The key its signature names, when it can be read.
    pub key: Option<Key>,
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
/// (or `gpgsig-sha256`) field, armour and body, and its first `committer`
/// line. The header ends at the first empty line; nothing after it is
/// read.
#[derive(Debug, Default)]
struct Scan {
    kind: Option<Kind>,
    /// The signature field's lines (continuations without their leading
    /// space), at most [`MAX_SIG`] bytes.
    sig: Vec<u8>,
    /// The field being read is the signature.
    in_sig: bool,
    /// The signature was longer than [`MAX_SIG`]: no key is read.
    sig_over: bool,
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
        if self.in_sig {
            if let Some(more) = l.strip_prefix(b" ") {
                self.keep(more);
                return;
            }
            self.in_sig = false;
        }
        if self.kind.is_none() {
            for field in [&b"gpgsig "[..], b"gpgsig-sha256 "] {
                if let Some(v) = l.strip_prefix(field) {
                    self.kind = Some(Kind::of_armour(v));
                    self.in_sig = true;
                    self.sig.extend_from_slice(&v[..v.len().min(MAX_SIG)]);
                    return;
                }
            }
        }
        if self.committer.is_none() {
            if let Some(v) = l.strip_prefix(b"committer ") {
                self.committer = Some(ident(v));
            }
        }
    }

    /// A continuation line of the signature.
    fn keep(&mut self, more: &[u8]) {
        if self.sig_over || self.sig.len() + 1 + more.len() > MAX_SIG {
            self.sig_over = true;
            self.sig = Vec::new();
            return;
        }
        self.sig.push(b'\n');
        self.sig.extend_from_slice(more);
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
        let kind = self.kind.unwrap_or(Kind::Unsigned);
        let key = if self.sig_over {
            None
        } else {
            signer(kind, &self.sig)
        };
        Commit {
            id: id.to_string(),
            kind,
            key,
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

/// Your recent commits: of the commits before the run (newest first), the
/// first [`BASELINE_USE`] that are yours and not GitHub's.
fn recent<'a>(before: &'a [Commit], ids: &BTreeSet<String>) -> Vec<&'a Commit> {
    before
        .iter()
        .filter(|c| !web_flow(c) && yours(c, ids))
        .take(BASELINE_USE)
        .collect()
}

/// The baseline kind: of your recent commits, a kind more than half of
/// them have, if there are at least [`BASELINE_MIN`].
pub fn baseline(before: &[Commit], ids: &BTreeSet<String>) -> Option<Kind> {
    let usable: Vec<Kind> = recent(before, ids).iter().map(|c| c.kind).collect();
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

/// Whether a new commit is the run's by its date: dated in the run,
/// yours, and not GitHub's.
pub fn made_in_run(c: &Commit, ids: &BTreeSet<String>, started: i64) -> bool {
    !web_flow(c) && yours(c, ids) && c.time.is_none_or(|t| t >= started - SLACK_SECS)
}

/// Whether a new commit dated before the run is a candidate for a
/// rewrite: yours, not GitHub's.
fn dated_before(c: &Commit, ids: &BTreeSet<String>, started: i64) -> bool {
    !web_flow(c) && yours(c, ids) && c.time.is_some_and(|t| t < started - SLACK_SECS)
}

// --- Git's signing config ----------------------------------------------

/// Git's signing settings as a commit here would see them: the last value
/// of `commit.gpgSign`, `gpg.format` and `user.signingKey` in the config
/// files (includes and `includeIf` as git reads them), then in
/// `GIT_CONFIG_COUNT` and `GIT_CONFIG_PARAMETERS`, which git reads after
/// every file and in that order. A setting given with no value is `true`
/// for `commit.gpgSign` and empty (unusable) for the others.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SigningConfig {
    pub gpgsign: Option<String>,
    pub format: Option<String>,
    pub signingkey: Option<String>,
}

impl SigningConfig {
    /// One setting, by its name as given (any case).
    pub fn set(&mut self, key: &str, value: Option<&str>) {
        let v = |d: &str| Some(value.unwrap_or(d).to_string());
        match key.to_ascii_lowercase().as_str() {
            "commit.gpgsign" => self.gpgsign = v("true"),
            "gpg.format" => self.format = v(""),
            "user.signingkey" => self.signingkey = v(""),
            _ => {}
        }
    }

    /// The kind `gpg.format` names (`openpgp` when unset); `None` for a
    /// value git refuses.
    fn format_kind(&self) -> Option<Kind> {
        match self.format.as_deref() {
            None | Some("openpgp") => Some(Kind::Gpg),
            Some("ssh") => Some(Kind::Ssh),
            Some("x509") => Some(Kind::X509),
            _ => None,
        }
    }

    /// The kind a commit made here gets: unsigned when `commit.gpgSign` is
    /// false, `gpg.format`'s kind when it's true. `None` when
    /// `commit.gpgSign` isn't set, or a value is one git refuses.
    pub fn expected(&self) -> Option<Kind> {
        match parse_bool(self.gpgsign.as_deref()?)? {
            false => Some(Kind::Unsigned),
            true => self.format_kind(),
        }
    }

    /// `user.signingKey` as a key, when it can be compared with a
    /// signature without running gpg or ssh:
    ///
    /// - for `openpgp`, only an id or fingerprint ending in `!`: without
    ///   it gpg may sign with a subkey, whose id is another;
    /// - for `ssh`, a `key::` or `ssh-...` literal, or a key file (`~/`
    ///   is the home folder, a relative path is from `top`, the
    ///   worktree's top folder, as git runs ssh-keygen there): its `.pub`
    ///   next to it when there is one, else the file itself when it holds
    ///   a public key.
    pub fn key(&self, top: impl FnOnce() -> Option<PathBuf>, home: Option<&Path>) -> Option<Key> {
        let v = self.signingkey.as_deref()?.trim();
        if v.is_empty() {
            return None;
        }
        match self.format_kind()? {
            Kind::Gpg => gpg_key_of(v),
            Kind::Ssh => {
                if let Some(lit) = v.strip_prefix("key::") {
                    return ssh_public_key(lit);
                }
                if v.starts_with("ssh-") {
                    return ssh_public_key(v);
                }
                let path = if let Some(rest) = v.strip_prefix("~/") {
                    home?.join(rest)
                } else if v.starts_with('~') {
                    // Another user's home: not looked up.
                    return None;
                } else if Path::new(v).is_absolute() {
                    PathBuf::from(v)
                } else {
                    top()?.join(v)
                };
                key_file(&path)
            }
            _ => None,
        }
    }
}

/// A `user.signingKey` for gpg that names one key exactly: hex (with an
/// optional `0x` and spaces), 16, 40 or 64 digits, ending in `!`.
pub fn gpg_key_of(v: &str) -> Option<Key> {
    let v = v.trim().strip_suffix('!')?;
    let v = v
        .strip_prefix("0x")
        .or_else(|| v.strip_prefix("0X"))
        .unwrap_or(v);
    let digits: String = v.chars().filter(|c| *c != ' ').collect();
    let b = unhex(&digits)?;
    match b.len() {
        8 => Some(Key::PgpId(b.try_into().ok()?)),
        20 => Some(Key::PgpFingerprint {
            version: 4,
            bytes: b,
        }),
        32 => Some(Key::PgpFingerprint {
            version: 6,
            bytes: b,
        }),
        _ => None,
    }
}

/// The public key in an SSH key file: `path.pub` when `path` isn't one
/// and that exists, else `path`, whose first line must be a public key
/// (a private key file names none).
fn key_file(path: &Path) -> Option<Key> {
    let public = if path.extension().is_some_and(|e| e == "pub") {
        path.to_path_buf()
    } else {
        let mut p = path.as_os_str().to_owned();
        p.push(".pub");
        let p = PathBuf::from(p);
        if p.is_file() {
            p
        } else {
            path.to_path_buf()
        }
    };
    let mut text = String::new();
    std::fs::File::open(public)
        .ok()?
        .take(MAX_KEY_FILE)
        .read_to_string(&mut text)
        .ok()?;
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    ssh_public_key(line)
}

/// A git boolean: `true`, `yes`, `on`, `false`, `no`, `off` or empty (any
/// case), or an integer (with an optional `k`, `m` or `g`), true when not
/// zero.
pub fn parse_bool(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" => Some(true),
        "false" | "no" | "off" | "" => Some(false),
        l => {
            let (num, unit) = match l.as_bytes().last() {
                Some(b'k') => (&l[..l.len() - 1], 1i64 << 10),
                Some(b'm') => (&l[..l.len() - 1], 1 << 20),
                Some(b'g') => (&l[..l.len() - 1], 1 << 30),
                _ => (l, 1),
            };
            Some(num.parse::<i64>().ok()?.checked_mul(unit)? != 0)
        }
    }
}

/// The settings in the environment, in the order git reads them:
/// `GIT_CONFIG_COUNT`'s (at most 1000; an entry without its key or value
/// is skipped), then `GIT_CONFIG_PARAMETERS`' (what `git -c` passes on;
/// skipped whole when malformed, as git refuses it).
pub fn env_config(var: impl Fn(&str) -> Option<String>) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let n: usize = var("GIT_CONFIG_COUNT")
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or(0);
    for i in 0..n.min(1000) {
        let Some(k) = var(&format!("GIT_CONFIG_KEY_{i}")) else {
            continue;
        };
        if let Some(v) = var(&format!("GIT_CONFIG_VALUE_{i}")) {
            out.push((k, Some(v)));
        }
    }
    if let Some(p) = var("GIT_CONFIG_PARAMETERS") {
        out.extend(parse_config_parameters(&p).unwrap_or_default());
    }
    out
}

/// `GIT_CONFIG_PARAMETERS`: single-quoted words, `'key'='value'` (or
/// `'key'=` for an empty value) or the older `'key=value'` (`'key'` alone
/// has no value), separated by spaces; `'\''` and `'\!'` inside a word
/// stand for `'` and `!`. `None` when malformed.
pub fn parse_config_parameters(s: &str) -> Option<Vec<(String, Option<String>)>> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let old_style = |kv: String| match kv.split_once('=') {
        Some((k, v)) => (k.to_string(), Some(v.to_string())),
        None => (kv, None),
    };
    loop {
        while b.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        if i >= b.len() {
            return Some(out);
        }
        let (key, next) = sq_word(b, i)?;
        match next.map(|n| (n, b[n])) {
            None => {
                out.push(old_style(key));
                return Some(out);
            }
            Some((n, c)) if c.is_ascii_whitespace() => {
                out.push(old_style(key));
                i = n;
            }
            Some((n, b'=')) => {
                let j = n + 1;
                match b.get(j) {
                    Some(b'\'') => {
                        let (v, after) = sq_word(b, j)?;
                        out.push((key, Some(v)));
                        match after {
                            None => return Some(out),
                            Some(a) if b[a].is_ascii_whitespace() => i = a,
                            Some(_) => return None,
                        }
                    }
                    None => {
                        out.push((key, Some(String::new())));
                        return Some(out);
                    }
                    Some(c) if c.is_ascii_whitespace() => {
                        out.push((key, Some(String::new())));
                        i = j;
                    }
                    Some(_) => return None,
                }
            }
            Some(_) => return None,
        }
    }
}

/// The single-quoted word at `at` (git's `sq_dequote_step`): its text,
/// and where the input goes on after it (`None` at the end).
fn sq_word(b: &[u8], at: usize) -> Option<(String, Option<usize>)> {
    if b.get(at) != Some(&b'\'') {
        return None;
    }
    let mut out = Vec::new();
    let mut i = at + 1;
    loop {
        let c = *b.get(i)?;
        if c != b'\'' {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        match b.get(i) {
            None => return Some((String::from_utf8_lossy(&out).into_owned(), None)),
            Some(b'\\')
                if matches!(b.get(i + 1), Some(b'\'' | b'!')) && b.get(i + 2) == Some(&b'\'') =>
            {
                out.push(b[i + 1]);
                i += 3;
            }
            Some(_) => return Some((String::from_utf8_lossy(&out).into_owned(), Some(i))),
        }
    }
}

// --- The judgement -----------------------------------------------------

/// Where an expectation came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Git's config as the run started.
    Config,
    /// Your recent commits in the repository (and, for a key, the keys
    /// remembered from before).
    History,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Config => "config",
            Source::History => "history",
        }
    }
}

/// What the run's commits are expected to be signed with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expected {
    pub kind: Kind,
    /// Where [`Expected::kind`] came from.
    pub source: Source,
    /// `user.signingKey`, when it's comparable and of that kind; always
    /// from the config.
    pub key: Option<Key>,
}

impl Expected {
    /// What's expected, in words.
    fn words(&self) -> String {
        let mut s = match (self.source, self.kind) {
            (Source::Config, Kind::Unsigned) => {
                "git's config here doesn't sign commits (commit.gpgSign is false)".to_string()
            }
            (Source::Config, k) => format!(
                "git's config here signs with {} (commit.gpgSign, gpg.format)",
                k.label()
            ),
            (Source::History, Kind::Unsigned) => {
                "your recent commits in this repository are unsigned".to_string()
            }
            (Source::History, k) => format!(
                "your recent commits in this repository are signed with {}",
                k.label()
            ),
        };
        if let Some(k) = &self.key {
            s.push_str(&format!(", and user.signingKey is {}", k.name()));
        }
        s
    }
}

/// Why a commit is named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Another kind of signature.
    Kind,
    /// The expected kind, another key than `user.signingKey`.
    Key,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Kind => "kind",
            Reason::Key => "key",
        }
    }
}

/// A commit the warning names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flagged {
    pub id: String,
    pub kind: Kind,
    pub key: Option<Key>,
    pub reason: Reason,
}

/// The run's commits that are signed unlike what's expected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    pub expected: Expected,
    /// The run's commits signed otherwise, newest first.
    pub commits: Vec<Flagged>,
    /// Refs (full names, or `HEAD` for a detached worktree) whose new tip
    /// is one of them.
    pub refs: Vec<String>,
    /// How many new commits were examined.
    pub checked: usize,
    /// There were more new commits than [`MAX_NEW`].
    pub capped: bool,
    /// Git's signing config changed during the run.
    pub config_changed: bool,
}

/// A key the run signed with that wasn't known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewKey {
    pub key: Key,
    /// The run's commits signed with it, newest first.
    pub commits: Vec<String>,
}

/// The notice about keys not seen before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub expected: Expected,
    pub keys: Vec<NewKey>,
    /// The keys are in the store now, so they won't be named again.
    pub remembered: bool,
    pub config_changed: bool,
}

/// What the check found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub warning: Option<Mismatch>,
    pub notice: Option<Notice>,
}

/// What [`judge`] decides on.
#[derive(Debug, Clone, Copy)]
pub struct Inputs<'a> {
    /// The commits reachable at the start, newest first.
    pub before: &'a [Commit],
    /// The new commits, newest first, at most [`MAX_NEW`].
    pub new: &'a [Commit],
    /// Your identities.
    pub ids: &'a BTreeSet<String>,
    pub started: i64,
    pub capped: bool,
    /// New commits dated before the run that are the run's anyway (only
    /// local refs reach them).
    pub rewritten: &'a HashSet<String>,
    /// Git's signing config as the run started.
    pub config: &'a SigningConfig,
    /// [`SigningConfig::key`] of it.
    pub config_key: Option<&'a Key>,
    /// The keys remembered for the repository.
    pub remembered: &'a [Key],
    pub config_changed: bool,
}

/// [`judge`]'s decision.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    pub warning: Option<Mismatch>,
    pub notice: Option<Notice>,
    /// Keys to remember: your recent commits' and the run's that were
    /// accepted (a new key, after its notice, included), never a flagged
    /// commit's.
    pub remember: Vec<Key>,
}

/// The decision, by this table (the run's commits are those of yours that
/// are new and dated in the run or rewritten):
///
/// | `commit.gpgSign` | `gpg.format` | expected kind | source |
/// |---|---|---|---|
/// | true | `openpgp` or unset | GPG | config |
/// | true | `ssh` | SSH | config |
/// | true | `x509` | X.509 | config |
/// | false | any | unsigned | config |
/// | unset, or a value git refuses | | your recent commits' majority | history |
/// | unset, no majority | | nothing is checked | |
///
/// A run commit of another kind is named in the warning. One of the
/// expected kind (GPG or SSH) whose signature names its key:
///
/// | `user.signingKey` comparable and of that kind | key | outcome |
/// |---|---|---|
/// | yes | the same, or can't be told | accepted |
/// | yes | another | named in the warning |
/// | no | in your recent commits or remembered | accepted |
/// | no | neither | one notice; remembered |
pub fn judge(i: &Inputs) -> Verdict {
    let mut v = Verdict::default();
    let ours: Vec<&Commit> = i
        .new
        .iter()
        .filter(|c| made_in_run(c, i.ids, i.started) || i.rewritten.contains(&c.id))
        .filter(|c| !web_flow(c) && yours(c, i.ids))
        .collect();
    if ours.is_empty() {
        return v;
    }
    let (kind, source) = match i.config.expected() {
        Some(k) => (k, Source::Config),
        None => match baseline(i.before, i.ids) {
            Some(k) => (k, Source::History),
            None => return v,
        },
    };
    let expected = Expected {
        kind,
        source,
        key: i.config_key.filter(|k| k.kind() == kind).cloned(),
    };
    let accepted = |c: &Commit| -> bool {
        c.kind == kind
            && match (&expected.key, &c.key) {
                (Some(e), Some(k)) => e.same(k) != Some(false),
                _ => true,
            }
    };
    let known: Vec<&Key> = recent(i.before, i.ids)
        .into_iter()
        .filter(|c| accepted(c))
        .filter_map(|c| c.key.as_ref())
        .collect();
    v.remember.extend(known.iter().map(|k| (*k).clone()));
    let mut flagged = Vec::new();
    let mut fresh: Vec<NewKey> = Vec::new();
    for c in ours {
        let flag = |reason| Flagged {
            id: c.id.clone(),
            kind: c.kind,
            key: c.key.clone(),
            reason,
        };
        if c.kind != kind {
            flagged.push(flag(Reason::Kind));
            continue;
        }
        let Some(k) = &c.key else {
            continue;
        };
        if let Some(e) = &expected.key {
            if e.same(k) == Some(false) {
                flagged.push(flag(Reason::Key));
                continue;
            }
        } else if !known
            .iter()
            .copied()
            .chain(i.remembered)
            .any(|h| h.same(k) == Some(true))
        {
            match fresh.iter_mut().find(|n| n.key.same(k) == Some(true)) {
                Some(n) => n.commits.push(c.id.clone()),
                None => fresh.push(NewKey {
                    key: k.clone(),
                    commits: vec![c.id.clone()],
                }),
            }
        }
        v.remember.push(k.clone());
    }
    let mut seen = HashSet::new();
    v.remember.retain(|k| seen.insert(k.clone()));
    if !flagged.is_empty() {
        v.warning = Some(Mismatch {
            expected: expected.clone(),
            commits: flagged,
            refs: Vec::new(),
            checked: i.new.len(),
            capped: i.capped,
            config_changed: i.config_changed,
        });
    }
    if !fresh.is_empty() {
        v.notice = Some(Notice {
            expected,
            keys: fresh,
            remembered: false,
            config_changed: i.config_changed,
        });
    }
    v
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

/// The sentence about a config change, for a message.
fn changed_words(changed: bool, source: Source) -> &'static str {
    match (changed, source) {
        (false, _) => "",
        (true, Source::Config) => {
            " Git's signing config here changed during the run; this compares with it as the \
             run started."
        }
        (true, Source::History) => " Git's signing config here changed during the run.",
    }
}

/// A list of short ids, at most [`NAMED`] of them and how many more.
fn some_ids<'a>(ids: impl Iterator<Item = &'a str>) -> String {
    let ids: Vec<&str> = ids.map(short).collect();
    let mut s = ids[..ids.len().min(NAMED)].join(", ");
    if ids.len() > NAMED {
        s.push_str(&format!(" and {} more", ids.len() - NAMED));
    }
    s
}

impl Mismatch {
    /// The warning's text, safe for a terminal: ids are hex, key names are
    /// hex or base64, and ref names have every control and reordering
    /// character escaped.
    pub fn message(&self) -> String {
        // Grouped by kind, then by key for a key mismatch.
        let mut groups: BTreeMap<(Kind, Option<String>), Vec<&str>> = BTreeMap::new();
        for c in &self.commits {
            let key = match c.reason {
                Reason::Kind => None,
                Reason::Key => c.key.as_ref().map(Key::name),
            };
            groups.entry((c.kind, key)).or_default().push(&c.id);
        }
        let groups: Vec<String> = groups
            .iter()
            .map(|((k, key), ids)| {
                let what = match key {
                    Some(key) => format!("{} key {key}", k.label()),
                    None => k.label().to_string(),
                };
                format!("{what}: {}", some_ids(ids.iter().copied()))
            })
            .collect();
        let mut m = format!(
            "commits from this run aren't signed as expected: {}. This run's: {}",
            self.expected.words(),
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
        m.push('.');
        m.push_str(changed_words(self.config_changed, self.expected.source));
        m.push_str(
            " Check git's signing setup (gpg.format, user.signingKey, commit.gpgSign) \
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
            "expected_kind": self.expected.kind.as_str(),
            "expected_key": self.expected.key.as_ref().map(Key::name),
            "source": self.expected.source.as_str(),
            "key_source": self.expected.key.as_ref().map(|_| Source::Config.as_str()),
            "commits": self.commits.iter().map(|c| json!({
                "id": c.id,
                "signature": c.kind.as_str(),
                "key": c.key.as_ref().map(Key::name),
                "reason": c.reason.as_str(),
            })).collect::<Vec<_>>(),
            "refs": self.refs,
            "checked": self.checked,
            "capped": self.capped,
            "config_changed": self.config_changed,
        })
    }
}

impl Notice {
    /// The notice's text: key names are hex or base64, ids hex.
    pub fn message(&self) -> String {
        let keys: Vec<String> = self
            .keys
            .iter()
            .map(|n| {
                format!(
                    "{} key {} ({})",
                    n.key.kind().label(),
                    n.key.name(),
                    some_ids(n.commits.iter().map(String::as_str))
                )
            })
            .collect();
        let mut m = format!(
            "this run signed commits with a key not seen in your commits in this repository \
             before: {}.",
            keys.join("; ")
        );
        m.push_str(if self.remembered {
            " It's remembered now, so it won't be named again."
        } else {
            " It couldn't be remembered, so it may be named again."
        });
        m.push_str(changed_words(self.config_changed, self.expected.source));
        m.push_str(" If it isn't yours, check git's signing setup (user.signingKey) before they're merged.");
        m
    }

    /// `{"type": "notice", "kind": "new_signing_key", ...}`, the fields a
    /// JSON event and a usage log line share.
    pub fn json(&self) -> Value {
        json!({
            "type": "notice",
            "kind": "new_signing_key",
            "message": self.message(),
            "expected_kind": self.expected.kind.as_str(),
            "source": self.expected.source.as_str(),
            "key_source": Source::History.as_str(),
            "keys": self.keys.iter().map(|n| json!({
                "key": n.key.name(),
                "signature": n.key.kind().as_str(),
                "commits": n.commits,
            })).collect::<Vec<_>>(),
            "remembered": self.remembered,
            "config_changed": self.config_changed,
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
fn git(setup: &Setup, dir: &Path) -> Command {
    let mut c = crate::git::command(dir);
    for (k, v) in &setup.git_env {
        match v {
            Some(v) => c.env(k, v),
            None => c.env_remove(k),
        };
    }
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
fn tips(setup: &Setup, dir: &Path, deadline: Instant) -> Option<Tips> {
    let mut c = git(setup, dir);
    c.args(["for-each-ref", FOR_EACH_REF]);
    let refs = parse_refs(&output(c, Vec::new(), deadline)?);
    // `-z` (git 2.36 and later) keeps a folder with a line feed in its
    // name whole; an older git refuses it, and gets the plain form.
    let list = |z: bool| {
        let mut c = git(setup, dir);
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

/// Walk the commits `include` reaches and `exclude` doesn't with
/// `rev-list --stdin` and `args`, reading its output with `read`. If git
/// refuses an id (an object deleted since), the ids it still has are tried
/// once more.
fn walk<R: Default + Send + 'static>(
    setup: &Setup,
    dir: &Path,
    include: &BTreeSet<&str>,
    exclude: &BTreeSet<&str>,
    args: &[String],
    deadline: Instant,
    read: impl Fn(&mut dyn Read) -> R + Clone + Send + 'static,
) -> Option<R> {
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
        let mut c = git(setup, dir);
        c.args(["rev-list", "--stdin"]).args(args);
        let (out, status) = run(c, input.into_bytes(), deadline, read.clone())?;
        status.success().then_some(out)
    };
    if include.is_empty() {
        return Some(R::default());
    }
    if let Some(c) = attempt(include, exclude) {
        return Some(c);
    }
    let have = existing(setup, dir, include.iter().chain(exclude).copied(), deadline)?;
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
        return Some(R::default());
    }
    attempt(&inc, &exc)
}

/// The commits `include` reaches and `exclude` doesn't, newest first, at
/// most `max`.
fn rev_list(
    setup: &Setup,
    dir: &Path,
    include: &BTreeSet<&str>,
    exclude: &BTreeSet<&str>,
    max: usize,
    deadline: Instant,
) -> Option<Vec<Commit>> {
    let args = ["--header".to_string(), format!("--max-count={max}")];
    walk(setup, dir, include, exclude, &args, deadline, read_records)
}

/// Which of `among` the commits `include` reaches and `exclude` doesn't
/// take in. Only ids are read, and only those in `among` kept.
fn reached(
    setup: &Setup,
    dir: &Path,
    include: &BTreeSet<&str>,
    exclude: &BTreeSet<&str>,
    among: &Arc<HashSet<String>>,
    deadline: Instant,
) -> Option<HashSet<String>> {
    let among = Arc::clone(among);
    walk(setup, dir, include, exclude, &[], deadline, move |r| {
        BufReader::new(r)
            .split(b'\n')
            .map_while(Result::ok)
            .filter_map(|l| String::from_utf8(l).ok())
            .filter(|l| among.contains(l.trim()))
            .map(|l| l.trim().to_string())
            .collect::<HashSet<String>>()
    })
}

/// Which of `ids` name a commit the repository has.
fn existing<'a>(
    setup: &Setup,
    dir: &Path,
    ids: impl Iterator<Item = &'a str>,
    deadline: Instant,
) -> Option<HashSet<String>> {
    let mut input = String::new();
    for i in ids {
        input.push_str(i);
        input.push('\n');
    }
    let mut c = git(setup, dir);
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
/// `user.email` or `committer.email` set through `GIT_CONFIG_COUNT` or
/// `GIT_CONFIG_PARAMETERS` in this process's environment (which the
/// agent's commands inherit but CodeSmith's own git ignores).
fn identities(setup: &Setup, dir: &Path, deadline: Instant) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    let mut c = git(setup, dir);
    c.args(["var", "GIT_COMMITTER_IDENT"]);
    if let Some(out) = output(c, Vec::new(), deadline) {
        if let (Some(e), _) = ident(&out) {
            ids.insert(e);
        }
    }
    ids.extend(env_identities(|k| setup.var(k)));
    ids
}

/// `user.email` and `committer.email` from the environment's settings
/// ([`env_config`]).
pub fn env_identities(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    env_config(var)
        .into_iter()
        .filter_map(|(k, v)| {
            let k = k.to_lowercase();
            let v = v?.trim().to_lowercase();
            (matches!(k.as_str(), "user.email" | "committer.email") && !v.is_empty()).then_some(v)
        })
        .collect()
}

/// Git's signing settings in `dir` ([`SigningConfig`]): the files', read
/// with the hardened git, then the environment's.
fn read_config(setup: &Setup, dir: &Path, deadline: Instant) -> SigningConfig {
    let mut cfg = SigningConfig::default();
    let mut c = git(setup, dir);
    c.args([
        "config",
        "-z",
        "--get-regexp",
        r"^(commit\.gpgsign|gpg\.format|user\.signingkey)$",
    ]);
    // Exit status 1 is "none set".
    if let Some((out, _)) = run(c, Vec::new(), deadline, |r| {
        let mut v = Vec::new();
        let _ = r.take(MAX_STORE_BYTES).read_to_end(&mut v);
        v
    }) {
        for rec in out.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let rec = String::from_utf8_lossy(rec);
            match rec.split_once('\n') {
                Some((k, v)) => cfg.set(k, Some(v)),
                None => cfg.set(&rec, None),
            }
        }
    }
    for (k, v) in env_config(|k| setup.var(k)) {
        cfg.set(&k, v.as_deref());
    }
    cfg
}

/// The first line of a git command's output, if it succeeded.
fn one_line(setup: &Setup, dir: &Path, args: &[&str], deadline: Instant) -> Option<String> {
    let mut c = git(setup, dir);
    c.args(args);
    let out = output(c, Vec::new(), deadline)?;
    let s = String::from_utf8(out).ok()?;
    let l = s.lines().next()?.to_string();
    (!l.is_empty()).then_some(l)
}

// --- Remembered keys ---------------------------------------------------

/// The keys seen in one repository, kept in CodeSmith's data folder
/// (`signing-keys/<hash>.json`, one file per repository, owner-only). A
/// repository is known by its common git folder, resolved: every worktree
/// of it shares that, and it needs no commit, where a root commit is
/// missing from a new repository and shared by every fork. A repository
/// moved or cloned again starts empty, and each key there is named once
/// more.
#[derive(Debug, Clone)]
pub struct Store {
    file: PathBuf,
    repo: PathBuf,
}

impl Store {
    /// The store for the repository whose common git folder is `repo`,
    /// under `dir`.
    pub fn at(dir: &Path, repo: &Path) -> Store {
        let digest = Sha256::digest(repo.as_os_str().as_encoded_bytes());
        Store {
            file: dir.join(format!("{}.json", hex(&digest[..16]).to_lowercase())),
            repo: repo.to_path_buf(),
        }
    }

    /// Its file.
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The keys kept, oldest first; none when the file is missing,
    /// unreadable, too large or malformed.
    pub fn load(&self) -> Vec<Key> {
        let mut text = String::new();
        let Ok(f) = std::fs::File::open(&self.file) else {
            return Vec::new();
        };
        if f.take(MAX_STORE_BYTES + 1)
            .read_to_string(&mut text)
            .is_err()
            || text.len() as u64 > MAX_STORE_BYTES
        {
            return Vec::new();
        }
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            return Vec::new();
        };
        let mut keys: Vec<Key> = v["keys"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .filter_map(Key::from_stored)
                    .collect()
            })
            .unwrap_or_default();
        let extra = keys.len().saturating_sub(MAX_KEYS);
        keys.drain(..extra);
        keys
    }

    /// Add `seen` (moved to the newest end when already kept), dropping
    /// the oldest past [`MAX_KEYS`]; the file is replaced atomically, and
    /// only when it changes. Whether every key in `seen` is kept now.
    pub fn remember(&self, seen: &[Key]) -> bool {
        let old = self.load();
        let mut keys: Vec<Key> = old.iter().filter(|k| !seen.contains(k)).cloned().collect();
        keys.extend(seen.iter().cloned());
        let extra = keys.len().saturating_sub(MAX_KEYS);
        keys.drain(..extra);
        if keys == old {
            return true;
        }
        let body = json!({
            "repo": self.repo.to_string_lossy(),
            "keys": keys.iter().map(Key::stored).collect::<Vec<_>>(),
        });
        let mut bytes = serde_json::to_vec_pretty(&body).unwrap_or_default();
        bytes.push(b'\n');
        crate::paths::write_private(&self.file, &bytes).is_ok() && seen.len() <= MAX_KEYS
    }
}

// --- The run -----------------------------------------------------------

/// Where the check reads its environment and keeps the keys it has seen.
/// [`Setup::default`] is the process's own: its environment and
/// CodeSmith's data folder.
#[derive(Debug, Clone, Default)]
pub struct Setup {
    /// Variables set (`Some`) on, or removed (`None`) from, every git
    /// command.
    pub git_env: Vec<(String, Option<String>)>,
    /// The environment as the check reads it (`GIT_CONFIG_COUNT`,
    /// `GIT_CONFIG_PARAMETERS`, `HOME`); `None` is the process's.
    pub vars: Option<BTreeMap<String, String>>,
    /// The folder the remembered keys are kept in; `None` is
    /// `signing-keys` in CodeSmith's data folder (none in unit tests).
    pub store: Option<PathBuf>,
}

impl Setup {
    fn var(&self, k: &str) -> Option<String> {
        match &self.vars {
            Some(m) => m.get(k).cloned(),
            None => std::env::var(k).ok(),
        }
    }

    fn store_dir(&self) -> Option<PathBuf> {
        if self.store.is_some() {
            return self.store.clone();
        }
        if cfg!(test) {
            None
        } else {
            Some(crate::paths::data_dir().join("signing-keys"))
        }
    }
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
    /// Git's signing config as the run started.
    pub config: SigningConfig,
    setup: Setup,
}

/// Record the refs and git's signing config in `dir` as a run starts;
/// `None` outside a repository (or when git can't be run).
pub fn start(dir: &Path) -> Option<Snapshot> {
    start_with(dir, Setup::default())
}

/// [`start`] with another [`Setup`].
pub fn start_with(dir: &Path, setup: Setup) -> Option<Snapshot> {
    let started = chrono::Utc::now().timestamp();
    let deadline = Instant::now() + START_DEADLINE;
    let tips = tips(&setup, dir, deadline)?;
    let config = read_config(&setup, dir, deadline);
    Some(Snapshot {
        dir: dir.to_path_buf(),
        here: resolved(dir),
        started,
        tips,
        config,
        setup,
    })
}

impl Snapshot {
    /// What the check found about the run's commits. Anything that fails
    /// or runs out of time gives nothing.
    pub fn finish(&self) -> Report {
        self.finish_with(|dir, deadline| identities(&self.setup, dir, deadline))
    }

    /// [`Snapshot::finish`] with `who` giving git's configured identities.
    fn finish_with(&self, who: impl FnOnce(&Path, Instant) -> BTreeSet<String>) -> Report {
        self.check(who).unwrap_or_default()
    }

    fn check(&self, who: impl FnOnce(&Path, Instant) -> BTreeSet<String>) -> Option<Report> {
        let deadline = Instant::now() + FINISH_DEADLINE;
        let setup = &self.setup;
        let now = tips(setup, &self.dir, deadline)?;
        let ours = runs_worktrees(&self.here, &self.tips.worktrees, &now.worktrees);
        let others = others(&self.here, &self.tips, &now);
        // Not new: what was there at the start, and what other worktrees
        // reach.
        let mut old = self.tips.all();
        old.extend(others.iter().map(String::as_str));
        let run_heads: BTreeSet<&str> = now
            .worktrees
            .iter()
            .zip(&ours)
            .filter(|(_, o)| **o)
            .filter_map(|(w, _)| w.head.as_deref())
            .collect();
        let tips_where = |prefixes: &[&str]| -> BTreeSet<&str> {
            now.refs
                .iter()
                .filter(|(r, _)| prefixes.iter().any(|p| r.starts_with(p)))
                .map(|(_, c)| c.as_str())
                .filter(|c| !old.contains(c))
                .collect()
        };
        let mut fresh = tips_where(&["refs/heads/", "refs/remotes/", "refs/tags/"]);
        fresh.extend(run_heads.iter().filter(|c| !old.contains(*c)));
        if fresh.is_empty() {
            return None;
        }
        let mut new = rev_list(setup, &self.dir, &fresh, &old, MAX_NEW + 1, deadline)?;
        let capped = new.len() > MAX_NEW;
        new.truncate(MAX_NEW);
        let ids = who(&self.dir, deadline);
        // Commits dated before the run count when only local refs reach
        // them: a rewrite that kept the dates.
        let late: HashSet<String> = new
            .iter()
            .filter(|c| dated_before(c, &ids, self.started))
            .map(|c| c.id.clone())
            .collect();
        let rewritten = if late.is_empty() {
            HashSet::new()
        } else {
            let mut local = tips_where(&["refs/heads/"]);
            local.extend(run_heads.iter().filter(|c| !old.contains(*c)));
            let remote = tips_where(&["refs/remotes/"]);
            let late = Arc::new(late);
            let from_local = reached(setup, &self.dir, &local, &old, &late, deadline);
            let from_remote = reached(setup, &self.dir, &remote, &old, &late, deadline);
            match (from_local, from_remote) {
                (Some(l), Some(r)) => l.difference(&r).cloned().collect(),
                _ => HashSet::new(),
            }
        };
        if !new
            .iter()
            .any(|c| made_in_run(c, &ids, self.started) || rewritten.contains(&c.id))
        {
            return None;
        }
        let before = rev_list(
            setup,
            &self.dir,
            &self.tips.counted(),
            &BTreeSet::new(),
            BASELINE_SCAN,
            deadline,
        )?;
        let config_changed = read_config(setup, &self.dir, deadline) != self.config;
        let home = setup.var("HOME").map(PathBuf::from);
        let config_key = self.config.key(
            || {
                one_line(
                    setup,
                    &self.dir,
                    &["rev-parse", "--show-toplevel"],
                    deadline,
                )
                .map(PathBuf::from)
            },
            home.as_deref(),
        );
        let store = setup.store_dir().and_then(|d| {
            let common = one_line(
                setup,
                &self.dir,
                &["rev-parse", "--git-common-dir"],
                deadline,
            )?;
            Some(Store::at(&d, &resolved(&self.dir.join(common))))
        });
        let remembered = store.as_ref().map(Store::load).unwrap_or_default();
        let mut v = judge(&Inputs {
            before: &before,
            new: &new,
            ids: &ids,
            started: self.started,
            capped,
            rewritten: &rewritten,
            config: &self.config,
            config_key: config_key.as_ref(),
            remembered: &remembered,
            config_changed,
        });
        let kept = match &store {
            Some(s) if !v.remember.is_empty() => s.remember(&v.remember),
            _ => false,
        };
        if let Some(n) = &mut v.notice {
            n.remembered = kept;
        }
        if let Some(m) = &mut v.warning {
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
                            **o && w.detached
                                && w.head.as_deref().is_some_and(|h| flagged.contains(h))
                        })
                        .map(|_| "HEAD".to_string()),
                )
                .collect();
            m.refs.dedup();
        }
        Some(Report {
            warning: v.warning,
            notice: v.notice,
        })
    }
}

#[cfg(test)]
#[path = "signatures_tests.rs"]
mod tests;
