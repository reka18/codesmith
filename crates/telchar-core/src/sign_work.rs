//! `telchar headless sign` (D101): sign a headless agent's work.
//!
//! A headless agent commits unsigned, on branches in git worktrees of the
//! user's repository, and never pushes. The sign command, run by the user
//! (or their foreground agent, behind a prompt that always asks), then:
//!
//! 1. finds the work ([`find_work`]): each worktree under the agent's
//!    folder, its branch and its base; a worktree with changes or leftover
//!    files, a branch already pushed, an empty one or one with merges is
//!    reported, not signed;
//! 2. shows it ([`summary`], [`diff`]);
//! 3. scans the diff and the messages ([`scan_work`]) for the user's
//!    forbidden terms and, always, AI attribution ([`attribution`]);
//! 4. squashes each branch into one commit, with a message the user edits
//!    ([`squash_message`], [`clean_message`]), unless told to keep them;
//! 5. re-signs every commit as the signing [`Profile`] ([`resign`]), with
//!    one sign-off for it when the agent signed off ([`rewrite_signoff`]);
//! 6. verifies it all ([`verify`]) and, on any failure, puts every branch
//!    back where it was ([`restore`]);
//! 7. prints the push and PR commands ([`next_commands`]) and runs neither.
//!
//! [`sign`] does all of it through an [`Io`], which the command line gives
//! a terminal, a pager and `$EDITOR`, and tests give scripted answers.
//!
//! Every git command comes from [`crate::git::command_env`] (hooks and
//! the repository's own programs are off: the worktrees are the agent's),
//! and every one that signs or verifies gets the profile's key, `gpg.program`
//! and `GNUPGHOME`, so nothing depends on the user's global config.
//! Nothing here fetches or pushes: no transport is allowed.

use anyhow::{anyhow, bail, Context, Result};
use regex::{Regex, RegexBuilder};
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The remote the printed push command names.
pub const REMOTE: &str = "origin";

/// The trailer key of a sign-off, as `git commit -s` writes it.
const SIGNOFF_KEY: &str = "Signed-off-by:";

/// Who signs the work: name, email, key, GPG home and `gpg.program`.
///
/// The agents module (`agent.json`, being built on another branch) has an
/// `agents::Profile` with the same fields; the two become one when the
/// branches meet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub email: String,
    /// What `user.signingkey` takes: a key id or fingerprint.
    pub key: String,
    /// `GNUPGHOME` for every git and gpg command; `None` keeps the
    /// environment's (gpg's default home).
    pub gnupghome: Option<PathBuf>,
    /// `gpg.program`; `None` is `gpg`.
    pub program: Option<PathBuf>,
}

impl Profile {
    /// `Name <email>`.
    pub fn ident(&self) -> String {
        format!("{} <{}>", self.name, self.email)
    }

    /// The profile's sign-off line, without a newline.
    pub fn signoff(&self) -> String {
        format!("{SIGNOFF_KEY} {}", self.ident())
    }

    fn program(&self) -> &OsStr {
        self.program
            .as_deref()
            .map(Path::as_os_str)
            .unwrap_or(OsStr::new("gpg"))
    }

    /// Refuse a profile git would reject or misread: an empty or
    /// multi-line name or email, angle brackets in either, or a key that
    /// reads as an option.
    pub fn check(&self) -> Result<()> {
        for (what, v) in [("name", &self.name), ("email", &self.email)] {
            if v.trim().is_empty() {
                bail!("the signing profile has no {what}");
            }
            if v.contains(['<', '>', '\n', '\r', '\0']) {
                bail!("the signing profile's {what} can't hold <, > or a line break");
            }
        }
        if self.key.trim().is_empty() {
            bail!("the signing profile has no key");
        }
        if self.key.starts_with('-') || self.key.contains(char::is_whitespace) {
            bail!("the signing profile's key isn't a key id or fingerprint");
        }
        Ok(())
    }

    /// The `-c` settings every signing or verifying git command takes.
    fn config_args(&self) -> Vec<OsString> {
        let mut prog = OsString::from("gpg.program=");
        prog.push(self.program());
        let mut prog2 = OsString::from("gpg.openpgp.program=");
        prog2.push(self.program());
        let mut out = Vec::new();
        for kv in [
            OsString::from(format!("user.name={}", self.name)),
            OsString::from(format!("user.email={}", self.email)),
            OsString::from(format!("user.signingkey={}", self.key)),
            OsString::from("gpg.format=openpgp"),
            prog,
            prog2,
        ] {
            out.push("-c".into());
            out.push(kv);
        }
        out
    }
}

/// How git is run: [`crate::git::command_env`] with extra variables on
/// every command (tests point `GIT_CONFIG_GLOBAL` at `/dev/null`).
#[derive(Debug, Clone, Default)]
pub struct Git {
    env: Vec<(String, OsString)>,
}

impl Git {
    /// Git as the user has it.
    pub fn new() -> Self {
        Git::default()
    }

    /// Git with `env` set on every command.
    pub fn with_env(env: Vec<(String, OsString)>) -> Self {
        Git { env }
    }

    fn cmd(&self, dir: &Path) -> Command {
        let env: Vec<(&str, &OsStr)> = self
            .env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_os_str()))
            .collect();
        let mut c = crate::git::command_env(dir, &env);
        c.stdin(Stdio::null());
        c
    }

    /// A git command with the profile's identity, key, program and home.
    fn signing(&self, dir: &Path, p: &Profile) -> Command {
        let mut c = self.cmd(dir);
        c.args(p.config_args());
        if let Some(h) = &p.gnupghome {
            c.env("GNUPGHOME", h);
        }
        c
    }

    /// A gpg command for the profile (its program and home).
    fn gpg(&self, p: &Profile) -> Command {
        let mut c = crate::child_env::scrubbed(p.program());
        for (k, v) in &self.env {
            c.env(k, v);
        }
        if let Some(h) = &p.gnupghome {
            c.env("GNUPGHOME", h);
        }
        c.stdin(Stdio::null());
        c
    }

    fn out(&self, dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
        output(self.cmd(dir).args(args), args)
    }

    fn text(&self, dir: &Path, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.out(dir, args)?)
            .trim_end()
            .to_string())
    }

    /// `git rev-parse --verify -q REV^{commit}`, or `None`.
    fn commit_id(&self, dir: &Path, rev: &str) -> Option<String> {
        let spec = format!("{rev}^{{commit}}");
        self.text(
            dir,
            &["rev-parse", "--verify", "-q", "--end-of-options", &spec],
        )
        .ok()
        .filter(|s| !s.is_empty())
    }
}

/// Run `c`; its stdout when it succeeds, else an error with its stderr.
fn output(c: &mut Command, what: &[&str]) -> Result<Vec<u8>> {
    let o = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("couldn't run git {}", what.join(" ")))?;
    if !o.status.success() {
        bail!(
            "git {} failed: {}",
            what.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        );
    }
    Ok(o.stdout)
}

/// The user's own setting `key`: from the global config, else the
/// system's, never the repository's (an agent can write that one: a
/// `gpg.program` there would run its program with the user's key).
pub fn user_config(git: &Git, dir: &Path, key: &str) -> Option<String> {
    ["--global", "--system"].iter().find_map(|scope| {
        git.text(dir, &["config", scope, "--includes", "--get", key])
            .ok()
            .filter(|v| !v.is_empty())
    })
}

// ---------------------------------------------------------------------------
// Finding the work
// ---------------------------------------------------------------------------

/// A worktree of the repository, under the agent's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// The branch checked out, without `refs/heads/`; `None` when detached.
    pub branch: Option<String>,
    /// Changed tracked files (`git status` lines).
    pub dirty: Vec<String>,
    /// Untracked files, and a `.commitmsg` even when ignored.
    pub leftovers: Vec<String>,
    /// Git lists it, but its folder is gone.
    pub missing: bool,
}

/// The worktrees of `repo` whose folders are under `folder`.
pub fn worktrees(git: &Git, repo: &Path, folder: &Path) -> Result<Vec<Worktree>> {
    let folder = folder
        .canonicalize()
        .with_context(|| format!("no worktrees folder at {}", folder.display()))?;
    let raw = git.out(repo, &["worktree", "list", "--porcelain", "-z"])?;
    let mut out = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut branch = None;
    let mut prunable = false;
    let mut flush =
        |path: &mut Option<PathBuf>, branch: &mut Option<String>, prunable: &mut bool| {
            if let Some(p) = path.take() {
                out.push((p, branch.take(), *prunable));
            }
            *branch = None;
            *prunable = false;
        };
    for field in raw.split(|&b| b == 0) {
        let f = String::from_utf8_lossy(field);
        if f.is_empty() {
            flush(&mut path, &mut branch, &mut prunable);
        } else if let Some(p) = f.strip_prefix("worktree ") {
            flush(&mut path, &mut branch, &mut prunable);
            path = Some(PathBuf::from(p));
        } else if let Some(b) = f.strip_prefix("branch ") {
            branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
        } else if f.starts_with("prunable") {
            prunable = true;
        }
    }
    flush(&mut path, &mut branch, &mut prunable);
    let mut found = Vec::new();
    for (p, branch, prunable) in out {
        let real = p.canonicalize().unwrap_or_else(|_| p.clone());
        if !real.starts_with(&folder) || real == folder {
            continue;
        }
        let missing = prunable || !real.is_dir();
        let (dirty, leftovers) = if missing {
            (Vec::new(), Vec::new())
        } else {
            status(git, &real)?
        };
        found.push(Worktree {
            path: real,
            branch,
            dirty,
            leftovers,
            missing,
        });
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

/// A worktree's changed tracked files and its leftovers.
fn status(git: &Git, dir: &Path) -> Result<(Vec<String>, Vec<String>)> {
    let raw = git.out(
        dir,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            crate::git::SUBMODULE_SAFETY,
        ],
    )?;
    let mut dirty = Vec::new();
    let mut leftovers = Vec::new();
    let mut fields = raw.split(|&b| b == 0);
    while let Some(f) = fields.next() {
        if f.len() < 4 {
            continue;
        }
        let xy = &f[..2];
        let name = String::from_utf8_lossy(&f[3..]).into_owned();
        if xy == b"??" {
            leftovers.push(name);
        } else {
            // A rename or copy names its source in the next field.
            if xy[0] == b'R' || xy[0] == b'C' {
                fields.next();
            }
            dirty.push(format!("{} {name}", String::from_utf8_lossy(xy)));
        }
    }
    // The agent's message file, even when the repository ignores it.
    if dir.join(".commitmsg").exists() && !leftovers.iter().any(|l| l == ".commitmsg") {
        leftovers.push(".commitmsg".into());
    }
    Ok((dirty, leftovers))
}

/// The ref a branch is compared with when no base is given: the remote's
/// default branch (`origin/HEAD`), else a local `main` or `master`, else
/// `init.defaultBranch`.
pub fn default_base(git: &Git, repo: &Path) -> Result<String> {
    if let Ok(r) = git.text(
        repo,
        &["symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD"],
    ) {
        if !r.is_empty() {
            return Ok(r);
        }
    }
    let mut names = vec!["main".to_string(), "master".to_string()];
    if let Some(d) = user_config(git, repo, "init.defaultBranch") {
        names.push(d);
    }
    for n in names {
        if git.commit_id(repo, &format!("refs/heads/{n}")).is_some() {
            return Ok(n);
        }
    }
    bail!("couldn't tell this repository's default branch: pass --base")
}

/// One of the agent's commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub author_name: String,
    pub author_email: String,
    /// As git stores it: seconds and zone (`1700000000 +0100`).
    pub author_date: String,
    /// The message, byte for byte.
    pub message: Vec<u8>,
    /// Its `encoding` header, if any.
    pub encoding: Option<String>,
}

impl Commit {
    /// The first line, for display.
    pub fn subject(&self) -> String {
        let text = String::from_utf8_lossy(&self.message);
        text.lines().next().unwrap_or("").to_string()
    }
}

/// Why a worktree's branch isn't signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skip {
    /// Its folder is gone.
    Missing,
    /// No branch checked out.
    Detached,
    /// Changed tracked files.
    Dirty(Vec<String>),
    /// Untracked files, or a `.commitmsg`.
    Leftovers(Vec<String>),
    /// No commits since its base.
    Empty,
    /// Every commit is on a remote already.
    Pushed,
    /// Some commits are on a remote already: re-signing would mean
    /// rewriting pushed work.
    PartlyPushed,
    /// Merge commits, which re-signing would flatten.
    Merges(Vec<String>),
}

impl std::fmt::Display for Skip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let list = |v: &[String]| v.join(", ");
        match self {
            Skip::Missing => write!(f, "its folder is gone (git worktree prune)"),
            Skip::Detached => write!(f, "no branch is checked out"),
            Skip::Dirty(v) => write!(f, "uncommitted changes: {}", list(v)),
            Skip::Leftovers(v) => write!(f, "leftover files: {}", list(v)),
            Skip::Empty => write!(f, "nothing to sign: no commits since its base"),
            Skip::Pushed => write!(f, "already pushed"),
            Skip::PartlyPushed => {
                write!(f, "partly pushed: re-signing would rewrite pushed commits")
            }
            Skip::Merges(v) => write!(
                f,
                "merge commits ({}): re-signing would flatten them; sign this branch by hand",
                list(v)
            ),
        }
    }
}

/// A worktree's branch, against its base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Work {
    pub worktree: PathBuf,
    pub branch: Option<String>,
    /// The ref compared with (`origin/main`, `main`, or `--base`).
    pub base_ref: String,
    /// The merge-base: the commit the agent's work starts after.
    pub base: String,
    /// The branch's tip when found.
    pub tip: String,
    /// Its commits since the base, oldest first.
    pub commits: Vec<Commit>,
    /// Why it isn't signed, if it isn't.
    pub skip: Option<Skip>,
}

impl Work {
    pub fn ready(&self) -> bool {
        self.skip.is_none()
    }

    /// The branch name ("(detached)" when none).
    pub fn name(&self) -> &str {
        self.branch.as_deref().unwrap_or("(detached)")
    }
}

/// The work in `repo`'s worktrees under `folder`: every branch, or only
/// `branch`, against `base` (default: [`default_base`]).
pub fn find_work(
    git: &Git,
    repo: &Path,
    folder: &Path,
    branch: Option<&str>,
    base: Option<&str>,
) -> Result<Vec<Work>> {
    let base_ref = match base {
        Some(b) => b.to_string(),
        None => default_base(git, repo)?,
    };
    if git.commit_id(repo, &base_ref).is_none() {
        bail!("the base {base_ref} isn't a commit in {}", repo.display());
    }
    let mut out = Vec::new();
    for wt in worktrees(git, repo, folder)? {
        if branch.is_some() && wt.branch.as_deref() != branch {
            continue;
        }
        out.push(work_in(git, repo, wt, &base_ref)?);
    }
    if let Some(b) = branch {
        if out.is_empty() {
            bail!("no worktree under {} has the branch {b}", folder.display());
        }
    }
    Ok(out)
}

fn work_in(git: &Git, repo: &Path, wt: Worktree, base_ref: &str) -> Result<Work> {
    let mut w = Work {
        worktree: wt.path.clone(),
        branch: wt.branch.clone(),
        base_ref: base_ref.to_string(),
        base: String::new(),
        tip: String::new(),
        commits: Vec::new(),
        skip: None,
    };
    let Some(branch) = wt.branch.clone() else {
        w.skip = Some(if wt.missing {
            Skip::Missing
        } else {
            Skip::Detached
        });
        return Ok(w);
    };
    if wt.missing {
        w.skip = Some(Skip::Missing);
        return Ok(w);
    }
    let tip = git
        .commit_id(repo, &format!("refs/heads/{branch}"))
        .ok_or_else(|| anyhow!("the branch {branch} has no commit"))?;
    w.tip = tip.clone();
    w.base = git.text(repo, &["merge-base", "--end-of-options", base_ref, &tip])?;
    if !wt.dirty.is_empty() {
        w.skip = Some(Skip::Dirty(wt.dirty));
        return Ok(w);
    }
    if !wt.leftovers.is_empty() {
        w.skip = Some(Skip::Leftovers(wt.leftovers));
        return Ok(w);
    }
    let range = format!("{}..{tip}", w.base);
    let all = lines(&git.text(repo, &["rev-list", "--reverse", &range])?);
    if all.is_empty() {
        w.skip = Some(Skip::Empty);
        return Ok(w);
    }
    let unpushed = lines(&git.text(repo, &["rev-list", &range, "--not", "--remotes"])?);
    if unpushed.is_empty() {
        w.skip = Some(Skip::Pushed);
        return Ok(w);
    }
    if unpushed.len() < all.len() {
        w.skip = Some(Skip::PartlyPushed);
        return Ok(w);
    }
    let merges = lines(&git.text(repo, &["rev-list", "--merges", &range])?);
    if !merges.is_empty() {
        w.skip = Some(Skip::Merges(
            merges
                .iter()
                .map(|m| m[..m.len().min(12)].to_string())
                .collect(),
        ));
        return Ok(w);
    }
    for id in all {
        w.commits.push(read_commit(git, repo, &id)?);
    }
    Ok(w)
}

fn lines(s: &str) -> Vec<String> {
    s.lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// A commit's author, date, encoding and message, from its raw object.
fn read_commit(git: &Git, repo: &Path, id: &str) -> Result<Commit> {
    let raw = git.out(repo, &["cat-file", "commit", id])?;
    let split = raw
        .windows(2)
        .position(|w| w == b"\n\n")
        .map(|i| (i, i + 2))
        .unwrap_or((raw.len(), raw.len()));
    let headers = String::from_utf8_lossy(&raw[..split.0]);
    let message = raw[split.1..].to_vec();
    let mut c = Commit {
        id: id.to_string(),
        author_name: String::new(),
        author_email: String::new(),
        author_date: String::new(),
        message,
        encoding: None,
    };
    for h in headers.lines() {
        if let Some(a) = h.strip_prefix("author ") {
            let (lt, gt) = (a.rfind('<'), a.rfind('>'));
            if let (Some(lt), Some(gt)) = (lt, gt) {
                c.author_name = a[..lt].trim().to_string();
                c.author_email = a[lt + 1..gt].to_string();
                c.author_date = a[gt + 1..].trim().to_string();
            }
        } else if let Some(e) = h.strip_prefix("encoding ") {
            c.encoding = Some(e.trim().to_string());
        }
    }
    Ok(c)
}

// ---------------------------------------------------------------------------
// Showing it
// ---------------------------------------------------------------------------

/// A branch's commits (oldest first) and `git diff --stat`, for display.
pub fn summary(git: &Git, repo: &Path, w: &Work) -> Result<String> {
    let mut s = String::new();
    for c in &w.commits {
        s.push_str(&format!(
            "  {} {}\n",
            &c.id[..c.id.len().min(12)],
            c.subject()
        ));
    }
    let mut args = vec!["diff", "--stat", "--no-color"];
    args.extend(crate::git::DIFF_SAFETY);
    args.extend([w.base.as_str(), w.tip.as_str(), "--"]);
    s.push_str(&String::from_utf8_lossy(&git.out(repo, &args)?));
    Ok(s)
}

/// A branch's whole diff against its base.
pub fn diff(git: &Git, repo: &Path, w: &Work) -> Result<Vec<u8>> {
    let mut args = vec!["diff", "--no-color"];
    args.extend(crate::git::DIFF_SAFETY);
    args.extend([w.base.as_str(), w.tip.as_str(), "--"]);
    git.out(repo, &args)
}

// ---------------------------------------------------------------------------
// The scan
// ---------------------------------------------------------------------------

/// Where a scan hit is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// A commit's message (the commit id, or `edited` for a squash
    /// message the user wrote).
    Message(String),
    /// A line the branch adds to a file.
    Diff(String),
}

/// A forbidden term or AI attribution found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub place: Place,
    /// The line, cut to [`HIT_LINE`] characters.
    pub line: String,
    /// The pattern that matched, or [`ATTRIBUTION`].
    pub rule: String,
}

/// What a hit's `rule` says for AI attribution.
pub const ATTRIBUTION: &str = "AI attribution";

/// How much of a line a hit keeps.
pub const HIT_LINE: usize = 200;

impl std::fmt::Display for Hit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let place = match &self.place {
            Place::Message(id) => format!("message of {}", &id[..id.len().min(12)]),
            Place::Diff(file) => format!("added to {file}"),
        };
        write!(f, "{place} ({}): {}", self.rule, self.line)
    }
}

/// Words naming an AI or a model, in an attribution line.
const AI_WORDS: &str = r"claude|anthropic|openai|chatgpt|gpt-?\d|codex|copilot|gemini|bard|llama|mistral|deepseek|qwen|grok|cursor|devin|aider|telchar|opencode|\bai\b|\bllm\b|\bbot\b|\[bot\]|assistant|\bmodel\b";

/// The AI attribution patterns every scan uses: a `Co-Authored-By` naming
/// an AI or a model, a "Generated with ..." line naming one, a
/// `Claude-Session:` trailer, and links to an AI session or chat.
pub fn attribution() -> &'static [Regex] {
    static RES: std::sync::OnceLock<Vec<Regex>> = std::sync::OnceLock::new();
    RES.get_or_init(|| {
        [
            format!(r"^\W*co-authored-by:.*({AI_WORDS})"),
            format!(r"^\W*(generated|written|created|made|authored)\s+(with|by|using)\b.*({AI_WORDS})"),
            r"^\W*claude-session:".to_string(),
            r"claude\.ai/(code/session|chat|share)|chatgpt\.com/(c|share|codex)/|chat\.openai\.com/(c|share)/".to_string(),
        ]
        .iter()
        .map(|p| {
            RegexBuilder::new(p)
                .case_insensitive(true)
                .build()
                .expect("built-in pattern")
        })
        .collect()
    })
}

/// The user's forbidden-term patterns, matched without regard to case.
pub fn compile_forbidden(patterns: &[String]) -> Result<Vec<Regex>> {
    patterns
        .iter()
        .map(|p| {
            RegexBuilder::new(p)
                .case_insensitive(true)
                .build()
                .with_context(|| format!("the forbidden pattern {p:?} isn't a valid pattern"))
        })
        .collect()
}

fn cut(line: &str) -> String {
    if line.chars().count() <= HIT_LINE {
        line.to_string()
    } else {
        let mut s: String = line.chars().take(HIT_LINE).collect();
        s.push('…');
        s
    }
}

/// The hits on one line: each forbidden pattern, then attribution (once).
fn scan_line(line: &str, place: &Place, forbidden: &[Regex], out: &mut Vec<Hit>) {
    for re in forbidden {
        if re.is_match(line) {
            out.push(Hit {
                place: place.clone(),
                line: cut(line.trim_end()),
                rule: re.as_str().to_string(),
            });
        }
    }
    if attribution().iter().any(|re| re.is_match(line)) {
        out.push(Hit {
            place: place.clone(),
            line: cut(line.trim_end()),
            rule: ATTRIBUTION.into(),
        });
    }
}

/// The hits in a commit message (`id` names it).
pub fn scan_message(id: &str, message: &[u8], forbidden: &[Regex]) -> Vec<Hit> {
    let mut out = Vec::new();
    let place = Place::Message(id.to_string());
    for line in String::from_utf8_lossy(message).lines() {
        scan_line(line, &place, forbidden, &mut out);
    }
    out
}

/// The hits in what a diff adds: its added lines and the names of the
/// files it adds or changes.
pub fn scan_diff(diff: &[u8], forbidden: &[Regex]) -> Vec<Hit> {
    let mut out = Vec::new();
    let mut file = String::new();
    for line in String::from_utf8_lossy(diff).lines() {
        if let Some(f) = line.strip_prefix("+++ ") {
            file = f.strip_prefix("b/").unwrap_or(f).to_string();
            if file != "/dev/null" {
                let place = Place::Diff(file.clone());
                for re in forbidden {
                    if re.is_match(&file) {
                        out.push(Hit {
                            place: place.clone(),
                            line: cut(&file),
                            rule: re.as_str().to_string(),
                        });
                    }
                }
            }
        } else if let Some(added) = line.strip_prefix('+') {
            scan_line(added, &Place::Diff(file.clone()), forbidden, &mut out);
        }
    }
    out
}

/// The hits in a branch's messages and diff.
pub fn scan_work(git: &Git, repo: &Path, w: &Work, forbidden: &[Regex]) -> Result<Vec<Hit>> {
    let mut out = Vec::new();
    for c in &w.commits {
        out.extend(scan_message(&c.id, &c.message, forbidden));
    }
    out.extend(scan_diff(&diff(git, repo, w)?, forbidden));
    Ok(out)
}

// ---------------------------------------------------------------------------
// Messages and sign-offs
// ---------------------------------------------------------------------------

fn is_signoff(line: &[u8]) -> bool {
    let t = trim_start(line);
    t.len() >= SIGNOFF_KEY.len()
        && t[..SIGNOFF_KEY.len()].eq_ignore_ascii_case(SIGNOFF_KEY.as_bytes())
}

fn trim_start(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|b| b.is_ascii_whitespace()).count();
    &s[n..]
}

fn trim_end(s: &[u8]) -> &[u8] {
    let n = s
        .iter()
        .rev()
        .take_while(|b| b.is_ascii_whitespace())
        .count();
    &s[..s.len() - n]
}

/// Whether a message has a `Signed-off-by` line.
pub fn has_signoff(message: &[u8]) -> bool {
    message.split(|&b| b == b'\n').any(is_signoff)
}

/// The number of `Signed-off-by` lines in a message.
pub fn signoff_count(message: &[u8]) -> usize {
    message
        .split(|&b| b == b'\n')
        .filter(|l| is_signoff(l))
        .count()
}

/// Whether a line is a trailer (`Key: value`, the key a token).
fn is_trailer(line: &[u8]) -> bool {
    let Some(colon) = line.iter().position(|&b| b == b':') else {
        return false;
    };
    colon > 0
        && line[..colon]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
}

/// `message` with every `Signed-off-by` line taken out and, when given,
/// `signoff` added as its last trailer: the agent's own sign-off is
/// replaced, never added to. The bytes are kept as they are (a message
/// need not be UTF-8); trailing blank lines go, and it ends in a newline.
pub fn rewrite_signoff(message: &[u8], signoff: Option<&str>) -> Vec<u8> {
    let kept: Vec<&[u8]> = message
        .split(|&b| b == b'\n')
        .filter(|l| !is_signoff(l))
        .collect();
    let mut body: Vec<&[u8]> = kept;
    while body.last().is_some_and(|l| trim_end(l).is_empty()) {
        body.pop();
    }
    let mut out = Vec::new();
    for (i, l) in body.iter().enumerate() {
        if i > 0 {
            out.push(b'\n');
        }
        out.extend_from_slice(trim_end_cr(l));
    }
    if let Some(s) = signoff {
        if !body.is_empty() {
            // Join the trailer block the message ends with, if it has one
            // (and a subject above it); else start one.
            let last_par: Vec<&&[u8]> = body
                .iter()
                .rev()
                .take_while(|l| !trim_end(l).is_empty())
                .collect();
            let trailers = last_par.len() < body.len() && last_par.iter().all(|l| is_trailer(l));
            out.extend_from_slice(if trailers { b"\n" } else { b"\n\n" });
        }
        out.extend_from_slice(s.as_bytes());
    }
    if !out.is_empty() {
        out.push(b'\n');
    }
    out
}

fn trim_end_cr(l: &[u8]) -> &[u8] {
    l.strip_suffix(b"\r").unwrap_or(l)
}

/// What the editor opens with for a squash: the commits' messages,
/// oldest first, without their sign-offs, and a note in `#` lines.
pub fn squash_message(commits: &[Commit], branch: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, c) in commits.iter().enumerate() {
        if i > 0 {
            out.push(b'\n');
        }
        out.extend(rewrite_signoff(&c.message, None));
    }
    out.extend_from_slice(
        format!(
            "\n# Squashing {} commit{} of {branch} into one. Write a message for the\n\
             # whole change. Lines starting with '#' are dropped, and an empty\n\
             # message stops the signing. The sign-off is added afterwards.\n",
            commits.len(),
            if commits.len() == 1 { "" } else { "s" }
        )
        .as_bytes(),
    );
    out
}

/// An edited message as git's `strip` cleanup leaves it: no `#` lines,
/// no trailing spaces, no blank lines at either end or more than one in
/// a row. Empty when nothing is left.
pub fn clean_message(edited: &[u8]) -> Vec<u8> {
    let mut lines: Vec<&[u8]> = Vec::new();
    for l in edited.split(|&b| b == b'\n') {
        if l.first() == Some(&b'#') {
            continue;
        }
        let l = trim_end(l);
        if l.is_empty() && lines.last().is_none_or(|p| p.is_empty()) {
            continue;
        }
        lines.push(l);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return Vec::new();
    }
    let mut out = lines.join(&b'\n');
    out.push(b'\n');
    out
}

/// Open `editor` (a shell command, as `$EDITOR` is) on a file holding
/// `initial`, and return what it holds afterwards. The file is in a new
/// private folder, removed afterwards.
pub fn edit_with(editor: &str, initial: &[u8]) -> Result<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!("telchar-sign-{}", crate::paths::random_token(8)));
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(&dir)
        .with_context(|| format!("couldn't make {}", dir.display()))?;
    let file = dir.join("COMMIT_EDITMSG");
    let result = (|| {
        std::fs::write(&file, initial)?;
        let status = Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("{editor} \"$@\""))
            .arg("sh")
            .arg(&file)
            .status()
            .with_context(|| format!("couldn't start the editor ({editor})"))?;
        if !status.success() {
            bail!("the editor ({editor}) failed: {status}");
        }
        Ok(std::fs::read(&file)?)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

// ---------------------------------------------------------------------------
// Re-signing, verifying, restoring
// ---------------------------------------------------------------------------

/// Squash each branch into one commit, or keep its commits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Squash,
    Keep,
}

/// A branch re-signed: where it was and where it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    pub branch: String,
    pub base: String,
    pub old_tip: String,
    pub new_tip: String,
    /// The commits made, oldest first.
    pub commits: Vec<String>,
    /// Whether each carries the profile's sign-off.
    pub signoff: bool,
    /// The author dates kept (keep mode), in order.
    pub author_dates: Vec<String>,
}

/// The fingerprints of the profile's key: its primary key and subkeys.
pub fn key_fingerprints(git: &Git, p: &Profile) -> Result<Vec<String>> {
    let key = p.key.trim_end_matches('!');
    let o = git
        .gpg(p)
        .args([
            "--batch",
            "--with-colons",
            "--fingerprint",
            "--fingerprint",
            "--",
            key,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("couldn't run {}", p.program().to_string_lossy()))?;
    if !o.status.success() {
        bail!(
            "the signing key {} isn't in the GPG home: {}",
            p.key,
            String::from_utf8_lossy(&o.stderr).trim()
        );
    }
    let fprs: Vec<String> = String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter(|l| l.starts_with("fpr:"))
        .filter_map(|l| l.split(':').nth(9))
        .filter(|f| !f.is_empty())
        .map(str::to_uppercase)
        .collect();
    if fprs.is_empty() {
        bail!("the signing key {} has no fingerprint", p.key);
    }
    Ok(fprs)
}

/// A commit to make: `tree` on `parent`.
struct NewCommit<'a> {
    tree: &'a str,
    parent: &'a str,
    message: &'a [u8],
    /// Kept from the agent's commit (keep mode); else now.
    author_date: Option<&'a str>,
    encoding: Option<&'a str>,
}

/// Make one signed commit as the profile.
fn commit_tree(git: &Git, repo: &Path, p: &Profile, n: NewCommit) -> Result<String> {
    let NewCommit {
        tree,
        parent,
        message,
        author_date,
        encoding,
    } = n;
    let mut c = git.signing(repo, p);
    if let Some(e) = encoding {
        c.arg("-c").arg(format!("i18n.commitEncoding={e}"));
    }
    let sign = format!("-S{}", p.key);
    c.args(["commit-tree", &sign, "-p", parent, "-F", "-", tree])
        .env("GIT_AUTHOR_NAME", &p.name)
        .env("GIT_AUTHOR_EMAIL", &p.email)
        .env("GIT_COMMITTER_NAME", &p.name)
        .env("GIT_COMMITTER_EMAIL", &p.email)
        .env_remove("GIT_COMMITTER_DATE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match author_date {
        Some(d) => c.env("GIT_AUTHOR_DATE", format!("@{d}")),
        None => c.env_remove("GIT_AUTHOR_DATE"),
    };
    let mut child = c.spawn().context("couldn't run git commit-tree")?;
    // Written from another thread: a long message must not fill the pipe
    // while git waits to write its output.
    let mut stdin = child.stdin.take().expect("piped");
    let msg = message.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&msg));
    let o = child.wait_with_output()?;
    let _ = writer.join();
    if !o.status.success() {
        bail!(
            "signing failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        );
    }
    let id = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if id.is_empty() {
        bail!("git commit-tree made no commit");
    }
    Ok(id)
}

/// Re-sign one branch as the profile: one commit with `message` (squash;
/// the edited message, cleaned), or each commit again (keep, author dates
/// kept). Each gets the profile's sign-off when the agent signed off any
/// of the branch's commits, and none of the agent's. The branch is moved
/// only if it is still where it was found.
pub fn resign(
    git: &Git,
    repo: &Path,
    p: &Profile,
    w: &Work,
    mode: Mode,
    message: Option<&[u8]>,
) -> Result<Signed> {
    let branch = w
        .branch
        .clone()
        .filter(|_| w.ready())
        .ok_or_else(|| anyhow!("{} isn't ready to sign", w.name()))?;
    let signoff = w.commits.iter().any(|c| has_signoff(&c.message));
    let line = p.signoff();
    let so = signoff.then_some(line.as_str());
    let tree = |rev: &str| git.text(repo, &["rev-parse", "--verify", &format!("{rev}^{{tree}}")]);
    let mut made = Vec::new();
    let mut dates = Vec::new();
    let mut parent = w.base.clone();
    match mode {
        Mode::Squash => {
            let m = message.ok_or_else(|| anyhow!("a squash needs a message"))?;
            if clean_message(m).is_empty() {
                bail!("the message for {branch} is empty");
            }
            let msg = rewrite_signoff(m, so);
            let enc = w.commits.iter().find_map(|c| c.encoding.as_deref());
            let t = tree(&w.tip)?;
            let id = commit_tree(
                git,
                repo,
                p,
                NewCommit {
                    tree: &t,
                    parent: &parent,
                    message: &msg,
                    author_date: None,
                    encoding: enc,
                },
            )?;
            made.push(id);
        }
        Mode::Keep => {
            for c in &w.commits {
                let msg = rewrite_signoff(&c.message, so);
                let t = tree(&c.id)?;
                let id = commit_tree(
                    git,
                    repo,
                    p,
                    NewCommit {
                        tree: &t,
                        parent: &parent,
                        message: &msg,
                        author_date: Some(&c.author_date),
                        encoding: c.encoding.as_deref(),
                    },
                )?;
                dates.push(c.author_date.clone());
                parent = id.clone();
                made.push(id);
            }
        }
    }
    let new_tip = made.last().cloned().expect("at least one commit");
    git.out(
        repo,
        &[
            "update-ref",
            "-m",
            "telchar headless sign",
            &format!("refs/heads/{branch}"),
            &new_tip,
            &w.tip,
        ],
    )
    .with_context(|| format!("{branch} moved while it was being signed"))?;
    Ok(Signed {
        branch,
        base: w.base.clone(),
        old_tip: w.tip.clone(),
        new_tip,
        commits: made,
        signoff,
        author_dates: dates,
    })
}

/// Everything wrong with a re-signed branch: each commit must have a good
/// signature (`G` or `U`) by the profile's key (`fprs`, a subkey's
/// included), the profile as author and committer, exactly one sign-off
/// (the profile's) when the agent signed off and none otherwise, and the
/// author dates kept (keep mode); the branch must be where it was put,
/// hold the same files as before, and its worktree must be clean.
pub fn verify(
    git: &Git,
    repo: &Path,
    p: &Profile,
    fprs: &[String],
    s: &Signed,
    w: &Work,
) -> Vec<String> {
    let mut problems = Vec::new();
    let mut bad = |m: String| problems.push(format!("{}: {m}", s.branch));
    match git.commit_id(repo, &format!("refs/heads/{}", s.branch)) {
        Some(t) if t == s.new_tip => {}
        Some(t) => bad(format!(
            "the branch is at {t}, not at the signed {}",
            s.new_tip
        )),
        None => bad("the branch is gone".into()),
    }
    let range = format!("{}..{}", s.base, s.new_tip);
    match git.text(repo, &["rev-list", "--reverse", "--parents", &range]) {
        Ok(list) => {
            let rows = lines(&list);
            let ids: Vec<&str> = rows.iter().filter_map(|r| r.split(' ').next()).collect();
            if ids != s.commits.iter().map(String::as_str).collect::<Vec<_>>() {
                bad("its commits aren't the ones signed".into());
            }
            if let Some(first) = rows.first() {
                if first.split(' ').nth(1) != Some(s.base.as_str()) {
                    bad("its first commit isn't on the base".into());
                }
            }
            if rows.iter().any(|r| r.split(' ').count() != 2) {
                bad("it has a merge commit".into());
            }
        }
        Err(e) => bad(e.to_string()),
    }
    let tree = |rev: &str| {
        git.text(repo, &["rev-parse", "--verify", &format!("{rev}^{{tree}}")])
            .ok()
    };
    if tree(&s.new_tip).is_none() || tree(&s.new_tip) != tree(&s.old_tip) {
        bad("its files differ from the agent's".into());
    }
    let want_signoff = p.signoff();
    for (i, id) in s.commits.iter().enumerate() {
        let short = &id[..id.len().min(12)];
        let mut c = git.signing(repo, p);
        c.args([
            "log",
            "-1",
            "--format=%G?%x00%GF%x00%GP%x00%an%x00%ae%x00%cn%x00%ce%x00%ad",
            "--date=raw",
            id,
        ]);
        let info = match output(&mut c, &["log", "-1", short]) {
            Ok(o) => String::from_utf8_lossy(&o).trim_end().to_string(),
            Err(e) => {
                bad(e.to_string());
                continue;
            }
        };
        let f: Vec<&str> = info.split('\0').collect();
        if f.len() < 8 {
            bad(format!("{short}: couldn't read its signature"));
            continue;
        }
        if f[0] != "G" && f[0] != "U" {
            bad(format!("{short}: the signature isn't good ({})", f[0]));
        }
        let signer = [f[1], f[2]]
            .iter()
            .any(|x| !x.is_empty() && fprs.iter().any(|k| k.eq_ignore_ascii_case(x)));
        if !signer {
            bad(format!(
                "{short}: signed by {}, not by the profile's key {}",
                if f[1].is_empty() { "no key" } else { f[1] },
                p.key
            ));
        }
        if f[3] != p.name || f[4] != p.email {
            bad(format!("{short}: the author is {} <{}>", f[3], f[4]));
        }
        if f[5] != p.name || f[6] != p.email {
            bad(format!("{short}: the committer is {} <{}>", f[5], f[6]));
        }
        if let Some(d) = s.author_dates.get(i) {
            if f[7] != d {
                bad(format!(
                    "{short}: the author date changed ({} for {d})",
                    f[7]
                ));
            }
        }
        match read_commit(git, repo, id) {
            Ok(c) => {
                let lines: Vec<String> = String::from_utf8_lossy(&c.message)
                    .lines()
                    .filter(|l| is_signoff(l.as_bytes()))
                    .map(|l| l.trim().to_string())
                    .collect();
                let ok = if s.signoff {
                    lines == [want_signoff.clone()]
                } else {
                    lines.is_empty()
                };
                if !ok {
                    bad(format!(
                        "{short}: its sign-offs are [{}], not [{}]",
                        lines.join("; "),
                        if s.signoff { want_signoff.as_str() } else { "" }
                    ));
                }
            }
            Err(e) => bad(e.to_string()),
        }
    }
    match status(git, &w.worktree) {
        Ok((d, l)) if d.is_empty() && l.is_empty() => {}
        Ok((d, l)) => bad(format!(
            "its worktree isn't clean: {}",
            d.into_iter().chain(l).collect::<Vec<_>>().join(", ")
        )),
        Err(e) => bad(e.to_string()),
    }
    problems
}

/// Put a re-signed branch back on its original tip, if it is still on the
/// signed one.
pub fn restore(git: &Git, repo: &Path, s: &Signed) -> Result<()> {
    git.out(
        repo,
        &[
            "update-ref",
            "-m",
            "telchar headless sign: restored",
            &format!("refs/heads/{}", s.branch),
            &s.old_tip,
            &s.new_tip,
        ],
    )
    .map(|_| ())
    .with_context(|| {
        format!(
            "couldn't put {} back on {}: reset it by hand",
            s.branch, s.old_tip
        )
    })
}

/// Why signing failed, after every branch was put back.
#[derive(Debug)]
pub struct Failed {
    pub problems: Vec<String>,
    /// Branches put back on their original tips.
    pub restored: Vec<String>,
    /// Branches that couldn't be put back, and why.
    pub unrestored: Vec<String>,
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "signing failed:")?;
        for p in &self.problems {
            writeln!(f, "  {p}")?;
        }
        if !self.restored.is_empty() {
            writeln!(f, "put back as they were: {}", self.restored.join(", "))?;
        }
        for u in &self.unrestored {
            writeln!(f, "NOT put back: {u}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Failed {}

/// Re-sign every branch in `works` (each with its squash message, by
/// index, in squash mode), then verify them all; on any failure, put back
/// every branch already moved.
pub fn sign_all(
    git: &Git,
    repo: &Path,
    p: &Profile,
    works: &[&Work],
    mode: Mode,
    messages: &[Option<Vec<u8>>],
) -> std::result::Result<Vec<Signed>, Failed> {
    let fail = |problems: Vec<String>, done: &[Signed]| {
        let mut f = Failed {
            problems,
            restored: Vec::new(),
            unrestored: Vec::new(),
        };
        for s in done {
            match restore(git, repo, s) {
                Ok(()) => f.restored.push(s.branch.clone()),
                Err(e) => f.unrestored.push(format!("{e:#}")),
            }
        }
        f
    };
    let fprs = match p.check().and_then(|_| key_fingerprints(git, p)) {
        Ok(f) => f,
        Err(e) => return Err(fail(vec![format!("{e:#}")], &[])),
    };
    let mut done = Vec::new();
    for (i, w) in works.iter().enumerate() {
        let msg = messages.get(i).and_then(|m| m.as_deref());
        match resign(git, repo, p, w, mode, msg) {
            Ok(s) => done.push(s),
            Err(e) => return Err(fail(vec![format!("{}: {e:#}", w.name())], &done)),
        }
    }
    let mut problems = Vec::new();
    for (s, w) in done.iter().zip(works) {
        problems.extend(verify(git, repo, p, &fprs, s, w));
    }
    if problems.is_empty() {
        Ok(done)
    } else {
        Err(fail(problems, &done))
    }
}

// ---------------------------------------------------------------------------
// The commands printed
// ---------------------------------------------------------------------------

/// A word as a POSIX shell reads it back unchanged.
pub fn sh_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:@%+=,".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// The base's branch name on the remote, for `gh pr create --base`:
/// `origin/main` is `main`.
pub fn base_branch(base_ref: &str) -> &str {
    base_ref
        .strip_prefix(&format!("{REMOTE}/"))
        .or_else(|| base_ref.strip_prefix("refs/heads/"))
        .unwrap_or(base_ref)
}

/// What to run next for a signed branch (printed, never run): push it,
/// then open a draft pull request.
pub fn next_commands(repo: &Path, branch: &str, base_ref: &str) -> Vec<String> {
    let r = sh_quote(&repo.display().to_string());
    let b = sh_quote(branch);
    vec![
        format!("git -C {r} push -u {REMOTE} {b}"),
        format!(
            "cd {r} && gh pr create --draft --head {b} --base {} --fill",
            sh_quote(base_branch(base_ref))
        ),
    ]
}

// ---------------------------------------------------------------------------
// The whole command
// ---------------------------------------------------------------------------

/// What the sign command talks to: the person running it.
pub trait Io {
    /// Show text (already safe to print is the implementer's job).
    fn say(&mut self, text: &str);
    /// Show a branch's diff (the command line pages it).
    fn show_diff(&mut self, branch: &str, diff: &[u8]);
    /// Ask a yes-or-no question; a person must answer it (the command line
    /// asks on the terminal, and fails without one).
    fn confirm(&mut self, question: &str) -> Result<bool>;
    /// Let the person edit a squash message.
    fn edit(&mut self, initial: &[u8]) -> Result<Vec<u8>>;
}

/// What to sign and how.
#[derive(Debug, Clone)]
pub struct Request {
    pub repo: PathBuf,
    pub worktrees: PathBuf,
    pub branch: Option<String>,
    pub base: Option<String>,
    pub mode: Mode,
    pub forbidden: Vec<String>,
    /// Go on despite scan hits (`--yes-forbidden`).
    pub yes_forbidden: bool,
    pub profile: Profile,
}

/// How a run ended without an error.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// No branch was ready.
    Nothing,
    /// The person said no.
    Declined,
    /// Signed and verified: each branch with the commands to run next.
    Signed(Vec<(String, Vec<String>)>),
}

/// The sign command: find, show, scan, confirm, squash or keep, re-sign,
/// verify (restoring on failure), and return the commands to run next.
pub fn sign(git: &Git, req: &Request, io: &mut dyn Io) -> Result<Outcome> {
    req.profile.check()?;
    let forbidden = compile_forbidden(&req.forbidden)?;
    let repo = req
        .repo
        .canonicalize()
        .with_context(|| format!("no repository at {}", req.repo.display()))?;
    let works = find_work(
        git,
        &repo,
        &req.worktrees,
        req.branch.as_deref(),
        req.base.as_deref(),
    )?;
    for w in &works {
        let place = w.worktree.display();
        match &w.skip {
            Some(s) => io.say(&format!("{} ({place}): not signed: {s}\n", w.name())),
            None => io.say(&format!(
                "{} ({place}): {} commit{} on {}\n",
                w.name(),
                w.commits.len(),
                if w.commits.len() == 1 { "" } else { "s" },
                w.base_ref
            )),
        }
    }
    let ready: Vec<&Work> = works.iter().filter(|w| w.ready()).collect();
    if ready.is_empty() {
        io.say("Nothing to sign.\n");
        return Ok(Outcome::Nothing);
    }
    let mut hits = Vec::new();
    for w in &ready {
        io.say(&format!("\n{}:\n{}", w.name(), summary(git, &repo, w)?));
        io.show_diff(w.name(), &diff(git, &repo, w)?);
        hits.extend(scan_work(git, &repo, w, &forbidden)?);
    }
    stop_on_hits(io, &hits, req.yes_forbidden)?;
    let p = &req.profile;
    // A key that isn't there fails now, before anyone is asked or edits.
    key_fingerprints(git, p)?;
    io.say(&format!(
        "\nSign as {} with key {}{}, {}.\n",
        p.ident(),
        p.key,
        p.gnupghome
            .as_ref()
            .map(|h| format!(" (GPG home {})", h.display()))
            .unwrap_or_default(),
        match req.mode {
            Mode::Squash => "squashing each branch into one commit",
            Mode::Keep => "keeping the commits",
        }
    ));
    let names: Vec<&str> = ready.iter().map(|w| w.name()).collect();
    if !io.confirm(&format!("Sign {}?", names.join(", ")))? {
        io.say("Nothing was changed.\n");
        return Ok(Outcome::Declined);
    }
    let mut messages = Vec::new();
    if req.mode == Mode::Squash {
        let mut hits = Vec::new();
        for w in &ready {
            let edited = clean_message(&io.edit(&squash_message(&w.commits, w.name()))?);
            if edited.is_empty() {
                bail!("the message for {} is empty: nothing was changed", w.name());
            }
            hits.extend(scan_message("edited", &edited, &forbidden));
            messages.push(Some(edited));
        }
        stop_on_hits(io, &hits, req.yes_forbidden)?;
    }
    let signed = sign_all(git, &repo, p, &ready, req.mode, &messages)?;
    let mut out = Vec::new();
    io.say("\nSigned and verified. Nothing was pushed; when you're ready:\n");
    for (s, w) in signed.iter().zip(&ready) {
        let cmds = next_commands(&repo, &s.branch, &w.base_ref);
        for c in &cmds {
            io.say(&format!("  {c}\n"));
        }
        out.push((s.branch.clone(), cmds));
    }
    Ok(Outcome::Signed(out))
}

fn stop_on_hits(io: &mut dyn Io, hits: &[Hit], go_on: bool) -> Result<()> {
    if hits.is_empty() {
        return Ok(());
    }
    io.say("\nForbidden terms or AI attribution found:\n");
    for h in hits {
        io.say(&format!("  {h}\n"));
    }
    if go_on {
        io.say("Going on anyway (--yes-forbidden).\n");
        Ok(())
    } else {
        bail!("nothing was signed: fix these, or run again with --yes-forbidden to sign anyway")
    }
}

#[cfg(test)]
#[path = "sign_work_tests.rs"]
mod tests;
