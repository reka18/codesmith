//! The upgrade from CodeSmith 0.8, which was renamed Telchar at 1.0
//! ([D76], [D104]): the one-time move of its folders, and the messages for
//! old names Telchar no longer reads. Every place that still knows an old
//! name is here, so it can be read in one go.
//!
//! - [`migrate`]: on the first run, the config and data folders move to
//!   their new names (`~/.config/codesmith` to `~/.config/telchar`, the
//!   data folder likewise), with `codesmith.json[c]` and `codesmith.db`
//!   (and its `-wal` and `-shm`) inside them renamed. Under a lock, so two
//!   processes starting at once move them once; safe to run again after an
//!   interruption; never over an existing Telchar folder; never through a
//!   symlink; never `~/.telchar`, which is another tool's. An old folder
//!   that can't be moved (or is a symlink) stops Telchar with an error
//!   rather than a new, empty folder beside it.
//! - Old names are not read, only reported, naming the new one: a
//!   `CODESMITH_*` variable ([`env_notices`]), a repository's
//!   `.codesmith/` folder ([`project_dir`]), config rules and settings
//!   naming the old tool ([`names_old_tool`]), a pairing link with the old
//!   scheme ([`OLD_SCHEME`]) and the old ticket header
//!   ([`OLD_TICKET_HEADER`]).
//! - What an upgrade may leave behind, which holds keys, stays guarded:
//!   the old folders and an old daemon's runtime files
//!   ([`old_runtime_paths`]).
//!
//! Telchar never stored anything in the system keychain (its keys are in
//! the data folder's `auth.json`, `mcp-auth.json` and `remote-key`, which
//! move with the folder), so there are no keychain items to carry over.
//!
//! [D76]: ../../../DECISIONLOG.md#d76
//! [D104]: ../../../docs/decisions/d104.md

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The release from which old names are no longer read.
pub const SINCE: &str = "1.0";

/// The old name, as folders and files had it.
pub const OLD: &str = "codesmith";
/// The new name, as folders and files have it.
pub const NEW: &str = "telchar";
/// The old variables' prefix.
pub const OLD_ENV_PREFIX: &str = "CODESMITH_";
/// The variables' prefix.
pub const ENV_PREFIX: &str = "TELCHAR_";
/// A repository's folder, as it was named.
pub const OLD_PROJECT_DIR: &str = ".codesmith";
/// A repository's folder.
pub const PROJECT_DIR: &str = ".telchar";
/// The config file names before the rename.
pub const OLD_CONFIG_NAMES: [&str; 2] = ["codesmith.json", "codesmith.jsonc"];
/// The session database's name before the rename.
pub const OLD_DB: &str = "codesmith.db";
/// The session database's name.
pub const DB: &str = "telchar.db";
/// A folder another tool (TxPipe's `telchar`) keeps in the home folder:
/// never read, written or moved.
pub const FOREIGN_HOME_DIR: &str = ".telchar";
/// The pairing link's scheme before 1.0: refused as an old machine's.
pub const OLD_SCHEME: &str = OLD;
/// The PTY connect-token header's name before 1.0: refused, with an error
/// naming the new one.
pub const OLD_TICKET_HEADER: &str = "x-codesmith-ticket";

/// Where the notices of this module already shown are kept, in the data
/// folder, so each is shown once.
const SHOWN_FILE: &str = "rename-notices.json";
/// Left inside a folder copied across filesystems until the old one is
/// gone, so an interrupted move finishes on the next run.
const MARKER: &str = ".telchar-migrated-from";
/// The prefix of a half-copied folder, beside its new place.
const PARTIAL: &str = ".telchar-migrating-";

// ---------------------------------------------------------------------------
// Notices.

/// A notice of this module: a line or a few, or the migration's summary,
/// which the TUI draws in sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Text(String),
    Summary(Summary),
}

static NOTICES: Mutex<Vec<Notice>> = Mutex::new(Vec::new());
static HELD: AtomicBool = AtomicBool::new(false);

/// Show `text`: on stderr, or kept for the TUI while it holds the screen
/// ([`hold`]).
pub fn notice(text: String) {
    if HELD.load(Ordering::SeqCst) {
        push(Notice::Text(text));
    } else {
        eprintln!("{text}");
    }
}

/// Show the migration's summary: on stderr, wrapped at the terminal's
/// width, or kept for the TUI while it holds the screen.
pub fn notice_summary(s: Summary) {
    if HELD.load(Ordering::SeqCst) {
        push(Notice::Summary(s));
    } else {
        eprintln!("{}", s.text(stderr_width()));
    }
}

fn push(n: Notice) {
    NOTICES.lock().unwrap_or_else(|e| e.into_inner()).push(n);
}

/// From now on, keep notices for the TUI ([`take`]) instead of printing
/// them under its screen.
pub fn hold() {
    HELD.store(true, Ordering::SeqCst);
}

/// The notices kept since [`hold`].
pub fn take() -> Vec<Notice> {
    std::mem::take(&mut *NOTICES.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Whether the notice `key` is new in `data_dir`'s record, recording it.
/// A record that can't be read or written counts as empty: the notice is
/// shown again rather than lost.
pub fn first_time(data_dir: &Path, key: &str) -> bool {
    let file = data_dir.join(SHOWN_FILE);
    let mut shown: BTreeSet<String> = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if !shown.insert(key.to_string()) {
        return false;
    }
    if std::fs::symlink_metadata(data_dir).is_ok_and(|m| m.is_dir()) {
        let tmp = data_dir.join(format!(".{SHOWN_FILE}.{}", crate::paths::random_token(6)));
        let text = serde_json::to_string_pretty(&shown).unwrap_or_default();
        if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &file).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Environment variables.

/// A `CODESMITH_*` variable that is set, which Telchar no longer reads.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct OldVar {
    /// `CODESMITH_X`.
    pub old: String,
    /// `TELCHAR_X`.
    pub new: String,
    /// Whether `TELCHAR_X` is set too (even to an empty value): that one
    /// is used, as it always is.
    pub new_set: bool,
}

/// The old variables among `vars`: each `CODESMITH_<NAME>` (with a name
/// after the prefix, matched case-sensitively, set even to an empty
/// value), with its `TELCHAR_<NAME>`.
pub fn old_vars(vars: &[(OsString, OsString)]) -> Vec<OldVar> {
    let names: BTreeSet<&OsString> = vars.iter().map(|(k, _)| k).collect();
    let mut out: Vec<OldVar> = vars
        .iter()
        .filter_map(|(k, _)| {
            let k = k.to_str()?;
            let rest = k.strip_prefix(OLD_ENV_PREFIX).filter(|r| !r.is_empty())?;
            let new = format!("{ENV_PREFIX}{rest}");
            let new_set = names.contains(&OsString::from(&new));
            Some(OldVar {
                old: k.to_string(),
                new,
                new_set,
            })
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// One line for each old variable in `vars`, naming the new one. Telchar
/// reads none of them: they're left as they are, for the user to rename.
pub fn env_notices(vars: &[(OsString, OsString)]) -> Vec<String> {
    old_vars(vars)
        .into_iter()
        .map(|v| {
            if v.new_set {
                format!(
                    "warning: {} is ignored since Telchar {SINCE} ({} is set and used): remove it where it is set.",
                    v.old, v.new
                )
            } else {
                format!(
                    "warning: {} is ignored since Telchar {SINCE}: rename it {} where it is set.",
                    v.old, v.new
                )
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// A repository's folder.

static PROJECTS_NOTED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// The repository folder in `dir`: `.telchar/`. An old `.codesmith/`
/// there is not read; it's reported once per folder in this process (see
/// [`note_project`]).
pub fn project_dir(dir: &Path) -> PathBuf {
    if std::fs::symlink_metadata(dir.join(OLD_PROJECT_DIR)).is_ok() {
        note_project(dir);
    }
    dir.join(PROJECT_DIR)
}

/// Tell the user, once per folder in this process, that its `.codesmith/`
/// isn't read.
pub fn note_project(dir: &Path) {
    {
        let mut noted = PROJECTS_NOTED.lock().unwrap_or_else(|e| e.into_inner());
        if !noted.insert(dir.to_path_buf()) {
            return;
        }
    }
    let both = std::fs::symlink_metadata(dir.join(PROJECT_DIR)).is_ok();
    notice(project_notice(dir, both));
}

/// The notice for a `.codesmith/` folder in `dir`, beside a `.telchar/`
/// when `both`.
pub fn project_notice(dir: &Path, both: bool) -> String {
    if both {
        format!(
            "warning: {} has a .codesmith/ folder beside its .telchar/: Telchar reads only .telchar/ (since {SINCE}). Move what you still need into .telchar/ and remove .codesmith/.",
            show(dir)
        )
    } else {
        format!(
            "warning: {} has a .codesmith/ folder, which Telchar no longer reads (since {SINCE}). Rename it there: git mv .codesmith .telchar",
            show(dir)
        )
    }
}

// ---------------------------------------------------------------------------
// The config and data folders.

/// One folder to move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub old: PathBuf,
    pub new: PathBuf,
}

impl Place {
    /// The `codesmith` folder beside `new` (its `telchar` folder).
    pub fn beside(new: &Path) -> Place {
        Place {
            old: new.with_file_name(OLD),
            new: new.to_path_buf(),
        }
    }
}

/// What [`migrate`] looks at.
#[derive(Debug, Clone)]
pub struct Plan {
    /// The config folder to move, unless `$TELCHAR_CONFIG_DIR` names one
    /// (which stays where it is).
    pub config: Option<Place>,
    /// The config folder Telchar reads, where `codesmith.json[c]` are
    /// renamed.
    pub config_dir: PathBuf,
    /// The data folder to move.
    pub data: Place,
    /// A session database named by `$TELCHAR_DB` (a tailbus bridge's): a
    /// `codesmith.db` beside a missing `telchar.db` there is renamed too.
    pub db: Option<PathBuf>,
    /// The home folder, whose `.telchar` is never touched.
    pub home: Option<PathBuf>,
}

impl Plan {
    /// This process's folders.
    pub fn from_env() -> Plan {
        let config_dir = crate::paths::config_dir();
        let custom = std::env::var_os("TELCHAR_CONFIG_DIR").is_some_and(|v| !v.is_empty());
        let data = crate::paths::data_dir();
        let db = crate::store::location();
        Plan {
            config: (!custom).then(|| Place::beside(&config_dir)),
            config_dir,
            data: Place::beside(&data),
            db: db.from_env.then_some(db.path),
            home: dirs::home_dir(),
        }
    }

    /// The folder whose lock serializes migrations: the data folder's
    /// parent, else the config folder's.
    fn lock_dir(&self) -> Option<PathBuf> {
        [Some(&self.data), self.config.as_ref()]
            .into_iter()
            .flatten()
            .filter_map(|p| p.new.parent())
            .find(|d| d.is_dir())
            .map(Path::to_path_buf)
    }
}

/// What [`migrate`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// Folders and files moved, from and to.
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// Old folders or files left because the new one exists: the new one
    /// is used and the old one ignored.
    pub both: Vec<(PathBuf, PathBuf)>,
    /// Old folders that are symlinks, left as they are (and not read).
    pub links: Vec<PathBuf>,
    /// Old folders whose move failed: Telchar stops until it succeeds, so
    /// nothing starts a new, empty folder beside them.
    pub stuck: Vec<PathBuf>,
    /// What could not be done, as sentences.
    pub failed: Vec<String>,
    /// Lines of the moved config that still say `codesmith`.
    pub mentions: Vec<String>,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self == &Report::default()
    }
}

/// How a folder or file is renamed; tests replace it to act out another
/// filesystem.
pub type Rename = dyn Fn(&Path, &Path) -> io::Result<()> + Sync;

/// `std::fs::rename`.
pub fn plain_rename(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::rename(from, to)
}

fn exists(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

/// Whether `p` is the home folder's `.telchar` or inside it.
fn foreign(p: &Path, home: Option<&Path>) -> bool {
    home.is_some_and(|h| p.starts_with(h.join(FOREIGN_HOME_DIR)))
}

/// Whether anything is left to migrate (without taking the lock).
fn pending(plan: &Plan) -> bool {
    let places = [plan.config.as_ref(), Some(&plan.data)];
    places.into_iter().flatten().any(|p| {
        exists(&p.old)
            || exists(&p.new.join(MARKER))
            || p.new.parent().is_some_and(|d| has_partial(d, &p.new))
    }) || OLD_CONFIG_NAMES
        .iter()
        .any(|n| exists(&plan.config_dir.join(n)))
        || db_dirs(plan)
            .iter()
            .any(|d| exists(&d.join(OLD_DB)) && !exists(&d.join(DB)))
}

fn db_dirs(plan: &Plan) -> Vec<PathBuf> {
    let mut out = vec![plan.data.new.clone()];
    if let Some(db) = &plan.db {
        if db.file_name().is_some_and(|n| n == DB) {
            if let Some(d) = db.parent() {
                out.push(d.to_path_buf());
            }
        }
    }
    out
}

fn partial_prefix(new: &Path) -> String {
    format!(
        "{PARTIAL}{}-",
        new.file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default()
    )
}

fn has_partial(dir: &Path, new: &Path) -> bool {
    let prefix = partial_prefix(new);
    std::fs::read_dir(dir).is_ok_and(|rd| {
        rd.flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(&prefix))
    })
}

/// Move what's left of the old folders and files to their new names (see
/// the module's notes). Quick when there's nothing to do: it then takes no
/// lock and writes nothing.
pub fn migrate(plan: &Plan, rename: &Rename) -> Report {
    let mut report = Report::default();
    if !pending(plan) {
        return report;
    }
    let _lock = plan.lock_dir().and_then(|d| Lock::take(&d).ok());
    let home = plan.home.as_deref();
    for place in [plan.config.as_ref(), Some(&plan.data)]
        .into_iter()
        .flatten()
    {
        move_dir(place, home, rename, &mut report);
    }
    // A moved folder keeps its old mode (a mount point, or one made 0755
    // by hand): the data folder holds logins and sessions, so it's made
    // private now, not only when the session store opens (#98).
    if report.moved.iter().any(|(_, to)| to == &plan.data.new) {
        if let Err(e) = crate::paths::tighten(&plan.data.new) {
            report.failed.push(format!(
                "couldn't make {} private: {e}; run chmod 700 on it",
                show(&plan.data.new)
            ));
        }
    }
    if !foreign(&plan.config_dir, home) && plan.config_dir.is_dir() {
        for (old, new) in OLD_CONFIG_NAMES.iter().zip(crate::config::NAMES) {
            move_file(
                &plan.config_dir.join(old),
                &plan.config_dir.join(new),
                rename,
                &mut report,
            );
        }
        // Only after a move: a later run has nothing new to point out.
        if !report.moved.is_empty() {
            for name in crate::config::NAMES {
                mentions(&plan.config_dir.join(name), &mut report);
            }
        }
    }
    for dir in db_dirs(plan) {
        if foreign(&dir, home) || !dir.is_dir() {
            continue;
        }
        move_db(&dir, rename, &mut report);
    }
    report
}

/// The session database's three files, the `-wal` first and the database
/// last: an interruption leaves the old database whole, with its WAL
/// either still beside it or already beside the new name, and the next run
/// moves the rest. Nothing moves when `telchar.db` is there.
fn move_db(dir: &Path, rename: &Rename, report: &mut Report) {
    let old = dir.join(OLD_DB);
    let new = dir.join(DB);
    if !exists(&old) {
        return;
    }
    if exists(&new) {
        report.both.push((old, new));
        return;
    }
    for suffix in ["-wal", "-shm", ""] {
        let from = dir.join(format!("{OLD_DB}{suffix}"));
        let to = dir.join(format!("{DB}{suffix}"));
        if exists(&from) && !exists(&to) {
            match std::fs::symlink_metadata(&from) {
                Ok(m) if m.is_dir() => {
                    report.failed.push(format!("{} is a folder", show(&from)));
                    return;
                }
                _ => {}
            }
            if let Err(e) = rename(&from, &to) {
                report.failed.push(format!(
                    "couldn't rename {} to {}: {e}; rename it yourself",
                    show(&from),
                    show(&to)
                ));
                return;
            }
            if suffix.is_empty() {
                report.moved.push((from, to));
            }
        }
    }
}

/// Rename one file (or the symlink there, never what it points to), unless
/// the new name is taken.
fn move_file(old: &Path, new: &Path, rename: &Rename, report: &mut Report) {
    let Ok(meta) = std::fs::symlink_metadata(old) else {
        return;
    };
    if exists(new) {
        report.both.push((old.to_path_buf(), new.to_path_buf()));
        return;
    }
    if meta.is_dir() {
        report.failed.push(format!("{} is a folder", show(old)));
        return;
    }
    match rename(old, new) {
        Ok(()) => report.moved.push((old.to_path_buf(), new.to_path_buf())),
        Err(e) => report.failed.push(format!(
            "couldn't rename {} to {}: {e}; rename it yourself",
            show(old),
            show(new)
        )),
    }
}

/// Lines of `file` that say `codesmith`, as `file:line`.
fn mentions(file: &Path, report: &mut Report) {
    // Not through a symlink to somewhere else: only a real file.
    if !std::fs::symlink_metadata(file).is_ok_and(|m| m.is_file()) {
        return;
    }
    let Ok(text) = std::fs::read_to_string(file) else {
        return;
    };
    let lines: Vec<String> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| l.to_ascii_lowercase().contains(OLD))
        .map(|(i, _)| (i + 1).to_string())
        .take(10)
        .collect();
    if !lines.is_empty() {
        report
            .mentions
            .push(format!("{} line {}", show(file), lines.join(", ")));
    }
}

fn move_dir(place: &Place, home: Option<&Path>, rename: &Rename, report: &mut Report) {
    let (old, new) = (&place.old, &place.new);
    if foreign(old, home) || foreign(new, home) {
        report.failed.push(format!(
            "{} is another tool's folder: not touched",
            show(new)
        ));
        return;
    }
    // A copy across filesystems that was interrupted after it was in
    // place: the old folder is what's left to remove.
    if let Ok(from) = std::fs::read_to_string(new.join(MARKER)) {
        if Path::new(from.trim()) == old.as_path() {
            if exists(old) && std::fs::symlink_metadata(old).is_ok_and(|m| m.is_dir()) {
                if let Err(e) = std::fs::remove_dir_all(old) {
                    report.failed.push(format!(
                        "{} was copied to {}, but couldn't be removed: {e}; remove it yourself",
                        show(old),
                        show(new)
                    ));
                    return;
                }
            }
            let _ = std::fs::remove_file(new.join(MARKER));
            report.moved.push((old.clone(), new.clone()));
            return;
        }
    }
    let Some(parent) = new.parent() else {
        return;
    };
    remove_partials(parent, new);
    let meta = match std::fs::symlink_metadata(old) {
        Ok(m) => m,
        Err(_) => return,
    };
    if meta.file_type().is_symlink() {
        // Pointed out once Telchar's folder is there; until then it stops
        // Telchar ([`blocked`]).
        if exists(new) {
            report.both.push((old.clone(), new.clone()));
        } else {
            report.links.push(old.clone());
        }
        return;
    }
    if !meta.is_dir() {
        report.failed.push(format!("{} is not a folder", show(old)));
        return;
    }
    if exists(new) {
        report.both.push((old.clone(), new.clone()));
        return;
    }
    match rename(old, new) {
        Ok(()) => report.moved.push((old.clone(), new.clone())),
        Err(e) if cross_device(&e) => copy_across(old, new, parent, report),
        Err(e) => {
            report.failed.push(format!(
                "couldn't move {} to {}: {e}; fix that, or move it yourself: mv {} {}",
                show(old),
                show(new),
                show(old),
                show(new)
            ));
            report.stuck.push(old.clone());
        }
    }
}

fn cross_device(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::EXDEV)
    }
    #[cfg(not(unix))]
    {
        let _ = e;
        false
    }
}

/// Half-copied folders from an interrupted copy (under the lock, any is
/// stale).
fn remove_partials(parent: &Path, new: &Path) {
    let prefix = partial_prefix(new);
    if let Ok(rd) = std::fs::read_dir(parent) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&prefix)
                && e.file_type().is_ok_and(|t| t.is_dir())
            {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// Copy `old` beside `new`, put the copy in place, then remove `old`.
fn copy_across(old: &Path, new: &Path, parent: &Path, report: &mut Report) {
    let partial = parent.join(format!(
        "{}{}",
        partial_prefix(new),
        crate::paths::random_token(6)
    ));
    let done = copy_tree(old, &partial)
        .and_then(|()| std::fs::write(partial.join(MARKER), old.display().to_string()))
        .and_then(|()| std::fs::rename(&partial, new));
    if let Err(e) = done {
        let _ = std::fs::remove_dir_all(&partial);
        if exists(new) {
            report.both.push((old.to_path_buf(), new.to_path_buf()));
        } else {
            report.failed.push(format!(
                "couldn't copy {} to {}: {e}; fix that, or move it yourself",
                show(old),
                show(new)
            ));
            report.stuck.push(old.to_path_buf());
        }
        return;
    }
    match std::fs::remove_dir_all(old) {
        Ok(()) => {
            let _ = std::fs::remove_file(new.join(MARKER));
        }
        Err(e) => report.failed.push(format!(
            "{} was copied to {}, but couldn't be removed: {e}; remove it yourself",
            show(old),
            show(new)
        )),
    }
    report.moved.push((old.to_path_buf(), new.to_path_buf()));
}

/// Copy a folder: files with their permissions, symlinks as symlinks
/// (never followed), folders with their permissions; sockets and other
/// special files are left out.
fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let t = e.file_type()?;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if t.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(std::fs::read_link(&src)?, &dst)?;
        } else if t.is_dir() {
            copy_tree(&src, &dst)?;
        } else if t.is_file() {
            std::fs::copy(&src, &dst)?;
        }
    }
    std::fs::set_permissions(to, std::fs::metadata(from)?.permissions())?;
    Ok(())
}

/// A path as shown: the home folder as `~`, control characters removed.
fn show(p: &Path) -> String {
    let s = match dirs::home_dir() {
        Some(h) if p.starts_with(&h) && h != Path::new("/") => {
            format!("~/{}", p.strip_prefix(&h).unwrap_or(p).display())
        }
        _ => p.display().to_string(),
    };
    clean(&s)
}

/// `s` without control or format characters, which could make a path show
/// as something else in a terminal.
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !crate::unicode::format_char(*c))
        .collect()
}

/// An exclusive `flock` on a folder, held until dropped.
struct Lock {
    #[cfg(unix)]
    _file: std::fs::File,
}

impl Lock {
    #[cfg(unix)]
    fn take(dir: &Path) -> io::Result<Lock> {
        use std::os::unix::io::AsRawFd;
        let f = std::fs::File::open(dir)?;
        loop {
            // SAFETY: a valid descriptor, owned by `f`.
            let r = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) };
            if r == 0 {
                return Ok(Lock { _file: f });
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }

    #[cfg(not(unix))]
    fn take(_dir: &Path) -> io::Result<Lock> {
        Ok(Lock {})
    }
}

/// The one summary of a migration: what moved, what didn't and what is
/// left to change by hand, in sections. Shown on stderr as
/// [`Summary::text`], and drawn by the TUI from [`Summary::lines`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub heading: String,
    /// Only the sections that apply.
    pub sections: Vec<Section>,
}

/// One part of a [`Summary`]: a title, an optional line about all of it,
/// and its items, each shown as a bullet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub note: Option<String>,
    pub items: Vec<String>,
}

/// What a line of [`Summary::lines`] is, for styling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Heading,
    Blank,
    Title,
    /// A section's note, or a bullet and its wrapped continuation.
    Detail,
}

/// The widest a summary's lines get, however wide the terminal: short
/// lines read better.
pub const MAX_WIDTH: usize = 100;

impl Summary {
    /// The summary as lines no wider than `width` (at most [`MAX_WIDTH`];
    /// at least 20): the heading, then each section after a blank line,
    /// its title, its note indented by two and its items as `  - `
    /// bullets, wrapped under their own text.
    pub fn lines(&self, width: usize) -> Vec<(Part, String)> {
        self.lines_at(width.clamp(20, MAX_WIDTH))
    }

    /// The summary with each item on one line, however long: what the
    /// record of notices shown keeps, so the width never changes it.
    pub fn plain(&self) -> String {
        self.lines_at(usize::MAX)
            .into_iter()
            .map(|(_, l)| l)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn lines_at(&self, w: usize) -> Vec<(Part, String)> {
        let mut out = Vec::new();
        for l in wrap_hanging(&self.heading, w, "", "") {
            out.push((Part::Heading, l));
        }
        for sec in &self.sections {
            out.push((Part::Blank, String::new()));
            for l in wrap_hanging(&sec.title, w, "", "  ") {
                out.push((Part::Title, l));
            }
            if let Some(n) = &sec.note {
                for l in wrap_hanging(n, w, "  ", "  ") {
                    out.push((Part::Detail, l));
                }
            }
            for item in &sec.items {
                for l in wrap_hanging(item, w, "  - ", "    ") {
                    out.push((Part::Detail, l));
                }
            }
        }
        out
    }

    /// The summary as text for a terminal `width` columns wide.
    pub fn text(&self, width: usize) -> String {
        self.lines(width)
            .into_iter()
            .map(|(_, l)| l)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// `text` wrapped at `width` columns at spaces, the first line after
/// `first` and the rest after `rest`; a word too long for a line (a long
/// path) is split.
fn wrap_hanging(text: &str, width: usize, first: &str, rest: &str) -> Vec<String> {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    let mut out = Vec::new();
    let mut line = first.to_string();
    let mut pad = first.width();
    for word in text.split_whitespace() {
        let started = line.width() > pad;
        if started && line.width() + 1 + word.width() > width {
            out.push(std::mem::replace(&mut line, rest.to_string()));
            pad = rest.width();
        } else if started {
            line.push(' ');
        }
        for c in word.chars() {
            let cw = c.width().unwrap_or(0);
            if line.width() > pad && line.width() + cw > width {
                out.push(std::mem::replace(&mut line, rest.to_string()));
                pad = rest.width();
            }
            line.push(c);
        }
    }
    out.push(line.trim_end().to_string());
    out
}

/// `s` with its first letter capitalised, as a bullet starts.
fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The summary of `report`: `None` when nothing happened.
pub fn summary(report: &Report) -> Option<Summary> {
    if report.is_empty() {
        return None;
    }
    let mut sections = Vec::new();
    if !report.moved.is_empty() {
        sections.push(Section {
            title: "Moved".into(),
            note: None,
            items: report
                .moved
                .iter()
                .map(|(from, to)| format!("{} → {}", show(from), show(to)))
                .collect(),
        });
    }
    let mut not_moved = Vec::new();
    for (old, new) in &report.both {
        not_moved.push(format!(
            "{} is not used: {} is. Remove the old one when you no longer need it.",
            show(old),
            show(new)
        ));
    }
    for link in &report.links {
        not_moved.push(format!(
            "{} is a symlink, so it wasn't moved, and Telchar doesn't read it. Make a telchar link to the same folder and remove this one: Telchar renames codesmith.json[c] and codesmith.db in it on its next run.",
            show(link)
        ));
    }
    for f in &report.failed {
        not_moved.push(capitalised(f));
    }
    if !not_moved.is_empty() {
        sections.push(Section {
            title: "Not moved".into(),
            note: None,
            items: not_moved,
        });
    }
    let mut by_hand: Vec<String> = report
        .mentions
        .iter()
        .map(|m| format!("{m} says codesmith: check the paths there."))
        .collect();
    by_hand.extend(
        [
            "Shell profiles and scripts that set CODESMITH_* variables: use TELCHAR_*.",
            "Scripts, aliases and editor settings that run `codesmith`: use `telchar` (there is no codesmith command any more).",
            "Config rules and settings that name codesmith (each load names the line).",
            "A repository's .codesmith/ folder: git mv .codesmith .telchar",
        ]
        .map(String::from),
    );
    sections.push(Section {
        title: "Change by hand".into(),
        note: Some(format!(
            "Telchar no longer reads the old names (since {SINCE}); it says so where it finds one."
        )),
        items: by_hand,
    });
    sections.push(Section {
        title: "Safe to delete".into(),
        note: Some("They hold nothing you need: delete them when CodeSmith isn't running.".into()),
        items: vec![
            "~/.local/state/codesmith".into(),
            "~/.cache/codesmith".into(),
        ],
    });
    Some(Summary {
        heading: "CodeSmith is now Telchar".into(),
        sections,
    })
}

/// The width of the terminal on stderr: `$COLUMNS`, else 80.
fn stderr_width() -> usize {
    #[cfg(unix)]
    {
        // SAFETY: TIOCGWINSZ fills a winsize; fd 2 is only read.
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(2, libc::TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 0 {
            return ws.ws_col as usize;
        }
    }
    std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.trim().parse().ok())
        .filter(|&c: &usize| c > 0)
        .unwrap_or(80)
}

/// Migrate this process's folders, show the summary, and say which old
/// variables are set and ignored. What the `telchar` command runs before
/// anything else reads a folder. An error ([`blocked`], [`stale_db`]) means
/// Telchar must stop: going on would start a new, empty folder beside the
/// user's old one. Notices held for the TUI are printed first then, since
/// the TUI won't show them.
pub fn run() -> Result<(), String> {
    let vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let r = run_with(&Plan::from_env(), &plain_rename, &vars);
    if r.is_err() && HELD.swap(false, Ordering::SeqCst) {
        for n in take() {
            match n {
                Notice::Text(t) => eprintln!("{t}"),
                Notice::Summary(s) => eprintln!("{}", s.text(stderr_width())),
            }
        }
    }
    r
}

/// [`run`] for `plan` and the environment `vars`, renaming with `rename`.
pub fn run_with(plan: &Plan, rename: &Rename, vars: &[(OsString, OsString)]) -> Result<(), String> {
    let report = migrate(plan, rename);
    if let Some(s) = summary(&report) {
        // Moves happen once; what failed, and a folder that is a symlink,
        // are shown every run until fixed; old folders left beside new
        // ones are mentioned once. The record's key is the text unwrapped,
        // so the terminal's width doesn't change it.
        if !report.moved.is_empty()
            || !report.failed.is_empty()
            || !report.links.is_empty()
            || first_time(&plan.data.new, &format!("left:{}", s.plain()))
        {
            notice_summary(s);
        }
    }
    // Every run: an old variable that is set is never read.
    for n in env_notices(vars) {
        notice(n);
    }
    if let Some(e) = blocked(plan, &report) {
        return Err(e);
    }
    if let Some(db) = &plan.db {
        if let Some(to) = stale_db(db, plan) {
            return Err(format!(
                "TELCHAR_DB names {}, in CodeSmith's old data folder, which moved to {}: set TELCHAR_DB to {}.",
                show(db),
                show(&plan.data.new),
                show(&to)
            ));
        }
    }
    Ok(())
}

/// Why Telchar must stop after `report`: an old config or data folder that
/// is a symlink, or whose move failed, with no Telchar folder yet. Telchar
/// no longer reads an old folder in place, and a new, empty one beside it
/// would split the user's logins and sessions, or leave their config's
/// rules (denies included) unapplied.
pub fn blocked(plan: &Plan, report: &Report) -> Option<String> {
    let places = [plan.config.as_ref(), Some(&plan.data)];
    let out: Vec<String> = places
        .into_iter()
        .flatten()
        .filter(|p| !exists(&p.new))
        .filter_map(|p| {
            if report.links.contains(&p.old) {
                Some(format!(
                    "{} is a symlink, so it wasn't moved, and Telchar no longer reads it. Make {} a link to the same folder and remove the old one; Telchar renames the old files in it on its next run.",
                    show(&p.old),
                    show(&p.new)
                ))
            } else if report.stuck.contains(&p.old) {
                Some(format!(
                    "{} couldn't be moved to {} (see above), and Telchar no longer reads it where it is. Fix that, or move it yourself: mv {} {}",
                    show(&p.old),
                    show(&p.new),
                    show(&p.old),
                    show(&p.new)
                ))
            } else {
                None
            }
        })
        .collect();
    if out.is_empty() {
        return None;
    }
    Some(format!(
        "{}\nTelchar won't start a new, empty folder beside CodeSmith's.",
        out.join("\n")
    ))
}

/// `db` (from `$TELCHAR_DB`) when it names a file in the old data folder,
/// which has moved to the new one: where that file is now. Opening `db`
/// would make a new, empty database in a new old folder. `None` when the
/// old folder (or `db`) is still there, nothing has moved, or `db` is
/// anywhere else.
pub fn stale_db(db: &Path, plan: &Plan) -> Option<PathBuf> {
    let rest = db.strip_prefix(&plan.data.old).ok()?;
    if exists(db) || exists(&plan.data.old) || !plan.data.new.is_dir() {
        return None;
    }
    let mut to = plan.data.new.join(rest);
    if to.file_name().is_some_and(|n| n == OLD_DB) {
        to.set_file_name(DB);
    }
    Some(to)
}

// ---------------------------------------------------------------------------
// Rules and settings that name the old tool.

/// Whether rules or settings in `v` name the old tool, which Telchar no
/// longer applies to itself: a `plugins` entry `codesmith`, or a rule or
/// policy whose action is `codesmith` or whose resource names it
/// (`codesmith *` for the shell, `~/.config/codesmith/*` for a read). Only
/// reported: nothing is changed.
pub fn names_old_tool(v: &serde_json::Value) -> bool {
    use serde_json::Value;
    if v.get("plugins")
        .and_then(Value::as_object)
        .is_some_and(|p| p.contains_key(OLD))
    {
        return true;
    }
    fn walk(v: &Value) -> bool {
        match v {
            Value::Object(o) => o.iter().any(|(k, x)| {
                let rules = matches!(k.as_str(), "permissions" | "policies")
                    && x.as_array().is_some_and(|r| r.iter().any(names_old));
                rules || walk(x)
            }),
            Value::Array(a) => a.iter().any(walk),
            _ => false,
        }
    }
    walk(v)
}

/// Whether `rule`'s action or resource names the old tool, in any case.
fn names_old(rule: &serde_json::Value) -> bool {
    let Some(o) = rule.as_object() else {
        return false;
    };
    ["action", "resource"].iter().any(|k| {
        o.get(*k)
            .and_then(|x| x.as_str())
            .is_some_and(|s| s.to_ascii_lowercase().contains(OLD))
    })
}

/// The lines of a config file's `text` that name the old tool, numbered
/// from 1.
pub fn old_name_lines(text: &str) -> Vec<usize> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| l.to_ascii_lowercase().contains(OLD))
        .map(|(i, _)| i + 1)
        .collect()
}

/// The warning for a config file whose `lines` name the old tool.
pub fn old_tool_warning(file: &str, lines: &[usize]) -> String {
    let at = lines
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let at = if at.is_empty() {
        String::new()
    } else {
        format!(" line {at}")
    };
    format!(
        "warning: {}{at} names `codesmith`. Rules and settings naming CodeSmith's tool no longer apply to `telchar` (since {SINCE}): rename it `telchar` there.",
        clean(file)
    )
}

static WARNED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// [`notice`] `text` once in this process.
pub fn notice_once(text: String) {
    if WARNED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(text.clone())
    {
        notice(text);
    }
}

// ---------------------------------------------------------------------------
// A CodeSmith daemon still running.

/// Where a CodeSmith 0.8 daemon still running keeps its runtime files:
/// the remote gateway's folder (its registration holds its control token),
/// the bus's and the shell daemon's socket folders, and the state folder's
/// `shelld`, `bus` and `remote*`. Guarded and protected like Telchar's own,
/// since such a daemon may still run after the upgrade. Patterns may end
/// in `*`.
pub fn old_runtime_paths() -> Vec<String> {
    let mut out = Vec::new();
    #[cfg(unix)]
    {
        let uid = crate::daemon::fs::euid();
        let mut bases = crate::bus::bases();
        bases.extend(crate::daemon::fs::user_bases());
        bases.push(PathBuf::from("/tmp"));
        bases.dedup();
        for b in bases {
            for kind in ["remote", "bus", "shelld"] {
                out.push(b.join(format!("{OLD}-{kind}-{uid}")).display().to_string());
            }
        }
    }
    let state = Place::beside(&crate::paths::state_dir()).old;
    out.push(state.join("shelld").display().to_string());
    out.push(state.join("bus").display().to_string());
    out.push(format!("{}/remote*", state.display()));
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
#[path = "legacy_tests.rs"]
mod tests;
