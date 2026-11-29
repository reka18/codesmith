//! The sessions' own temp folders (`TMPDIR` for a sandboxed command), and
//! removing them once nothing uses them.
//!
//! Every folder is in one root, `codesmith-sandbox-<uid>` in the system
//! temp folder, private to this user. Commands may write their session's
//! folder but not the root, so they can't touch another session's folder
//! or the lock files below.
//!
//! **Who uses a folder.** Each folder `<root>/<name>` has a lock file
//! `<root>/.locks/<name>.lock`. On macOS the sandbox protects that folder,
//! so a command can't take or hold a lock itself. On Linux it doesn't
//! (Landlock can only refuse a path by listing everything around it,
//! which here would mean every entry of `/tmp` for every command): a
//! command there could hold a lock, which at worst keeps a folder from
//! being removed or makes another session's first command fail after
//! [`LOCK_WAIT`] with a message saying so. Whatever may still run a command with that
//! `TMPDIR` holds a shared lock on it (a [`Hold`]):
//! - a session's commands, through its [`crate::tool::shell::Jobs`], from
//!   its first sandboxed command until the jobs handle is gone and the
//!   last of its commands, background jobs included, has exited;
//! - the shell daemon, for each command it runs, until it exits, so a
//!   command handed over to the next server keeps its folder.
//!
//! Several processes can hold the same session (the TUI, `serve`, ACP, a
//! resumed session); a lock taken in one process counts in every other.
//!
//! **Removing.** When a hold is let go, the folder is removed if nothing
//! else holds it (an exclusive lock taken without waiting). At the first
//! sandboxed command of each process, folders nobody holds (left by a
//! process that crashed) are swept the same way. Holders take their lock
//! before making the folder, and check after locking that the lock file
//! is still the one at its path, so a sweep can't remove a folder that
//! is about to be used. Nothing outside the root is removed, entries that
//! are symlinks or not this user's are left alone, and removal never
//! follows a symlink inside a folder (`std::fs::remove_dir_all`).
//!
//! A process a command detached from its process group on purpose isn't
//! tracked: once the session's other commands are done, its folder can go.

use std::path::{Path, PathBuf};

/// The root of the session temp folders: `codesmith-sandbox-<uid>` in the
/// system temp folder.
pub fn root() -> PathBuf {
    #[cfg(unix)]
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    #[cfg(not(unix))]
    let uid = 0;
    std::env::temp_dir().join(format!("codesmith-sandbox-{uid}"))
}

/// The folder name for a session: its id with anything but ASCII letters,
/// digits, `-` and `_` replaced by `_`, at most 64 characters.
pub fn folder_name(session_id: &str) -> String {
    let safe: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_".contains(c) {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if safe.is_empty() {
        "_".into()
    } else {
        safe
    }
}

/// Whether `name` could be one of [`folder_name`]'s: anything else in the
/// root is left alone.
fn is_folder_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
}

/// The session's own temp folder in `root`, made (private to this user)
/// when missing. `root` is made too, and refused when it is a symlink or
/// another user's.
pub fn session_tmp_in(root: &Path, session_id: &str) -> std::io::Result<PathBuf> {
    crate::paths::owned_private_dir(root)?;
    let dir = root.join(folder_name(session_id));
    crate::paths::owned_private_dir(&dir)?;
    Ok(super::canonical(&dir))
}

/// A shared lock on a session folder's lock file: while one is held, the
/// folder isn't removed. Dropping it lets go and removes the folder when
/// nothing else holds it.
#[derive(Debug)]
pub struct Hold {
    #[cfg(unix)]
    file: Option<std::fs::File>,
    root: PathBuf,
    name: String,
}

impl Hold {
    /// The folder this holds.
    pub fn dir(&self) -> PathBuf {
        self.root.join(&self.name)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            if let Some(f) = self.file.take() {
                unlock(f);
            }
            remove_unused(&self.root, &self.name);
        }
    }
}

/// Hold the folder for `session_id` in `root` (see [`Hold`]). Taken before
/// the folder is made, so a sweep in another process can't remove it in
/// between. Waits while a sweep or a removal holds the lock (a moment, at
/// most [`LOCK_WAIT`]).
pub fn hold_in(root: &Path, session_id: &str) -> std::io::Result<Hold> {
    crate::paths::owned_private_dir(root)?;
    let root = super::canonical(root);
    crate::paths::owned_private_dir(&locks_dir(&root))?;
    let name = folder_name(session_id);
    #[cfg(unix)]
    {
        let file = lock(&lock_path(&root, &name), false)?
            .ok_or_else(|| std::io::Error::other("the lock was refused"))?;
        Ok(Hold {
            file: Some(file),
            root,
            name,
        })
    }
    #[cfg(not(unix))]
    Ok(Hold { root, name })
}

/// Hold the folder a command's `TMPDIR` names, when it is one of the
/// session folders in [`root`] (as the shell daemon does for each command
/// it runs). `None` for any other folder.
pub fn hold_tmpdir(tmpdir: &str) -> Option<Hold> {
    hold_tmpdir_in(&root(), tmpdir)
}

/// [`hold_tmpdir`], with the root given.
pub fn hold_tmpdir_in(root: &Path, tmpdir: &str) -> Option<Hold> {
    let dir = Path::new(tmpdir.trim_end_matches('/'));
    let name = dir.file_name()?.to_str()?;
    if !is_folder_name(name) {
        return None;
    }
    let parent = super::canonical(dir.parent()?);
    if parent != super::canonical(root) {
        return None;
    }
    hold_in(root, name).ok()
}

/// Remove every folder in `root` nobody holds (see [`Hold`]), and lock
/// files whose folder is gone. Returns the folders removed. Does nothing
/// when `root` is missing, a symlink or another user's.
pub fn sweep_in(root: &Path) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    #[cfg(unix)]
    {
        if !root_is_ours(root) {
            return removed;
        }
        let root = super::canonical(root);
        let Ok(entries) = std::fs::read_dir(&root) else {
            return removed;
        };
        let mut names: Vec<String> = Vec::new();
        let mut add = |n: &str| {
            if is_folder_name(n) && !names.iter().any(|m| m == n) {
                names.push(n.to_string());
            }
        };
        for e in entries.flatten() {
            if let Some(n) = e.file_name().to_str() {
                add(n);
            }
        }
        // Lock files whose folder is gone.
        if root_is_ours(&locks_dir(&root)) {
            for e in std::fs::read_dir(locks_dir(&root))
                .into_iter()
                .flatten()
                .flatten()
            {
                if let Some(n) = e.file_name().to_str().and_then(|n| n.strip_suffix(".lock")) {
                    add(n);
                }
            }
        }
        names.sort();
        for name in names {
            let dir = root.join(&name);
            let existed = std::fs::symlink_metadata(&dir).is_ok();
            if remove_unused(&root, &name) && existed {
                removed.push(dir);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = root;
    removed
}

/// Sweep [`root`] once per process, on a thread of its own.
pub fn sweep_once() {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("codesmith-tmp-sweep".into())
            .spawn(|| {
                sweep_in(&root());
            });
    });
}

/// How long a holder waits for a removal to let go of a lock file.
pub const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The folder of the lock files (protected on macOS, see
/// [`super::protected`]).
pub fn locks_dir(root: &Path) -> PathBuf {
    root.join(".locks")
}

#[cfg(unix)]
fn lock_path(root: &Path, name: &str) -> PathBuf {
    locks_dir(root).join(format!("{name}.lock"))
}

/// Whether `root` is a real folder (not a symlink) owned by this user.
#[cfg(unix)]
fn root_is_ours(root: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(root).is_ok_and(|m| {
        // SAFETY: geteuid has no preconditions.
        m.file_type().is_dir() && m.uid() == unsafe { libc::geteuid() }
    })
}

/// Open (making it if missing) and lock `path`: shared and waiting, or
/// (`exclusive`) exclusive without waiting, `None` when something else
/// holds it. The file must be a regular file of this user's, never
/// reached through a symlink; after locking, it must still be the file at
/// `path` (a removal may have unlinked it meanwhile), else it is opened
/// again.
#[cfg(unix)]
fn lock(path: &Path, exclusive: bool) -> std::io::Result<Option<std::fs::File>> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::os::unix::io::AsRawFd;
    for _ in 0..64 {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let meta = file.metadata()?;
        // SAFETY: geteuid has no preconditions.
        if !meta.file_type().is_file() || meta.uid() != unsafe { libc::geteuid() } {
            return Err(std::io::Error::other(format!(
                "{} is not this user's lock file",
                path.display()
            )));
        }
        let op = if exclusive {
            libc::LOCK_EX | libc::LOCK_NB
        } else {
            libc::LOCK_SH | libc::LOCK_NB
        };
        let deadline = std::time::Instant::now() + LOCK_WAIT;
        let mut pause = std::time::Duration::from_millis(1);
        // SAFETY: flock on a descriptor this function owns.
        while unsafe { libc::flock(file.as_raw_fd(), op) } != 0 {
            let e = std::io::Error::last_os_error();
            match e.raw_os_error() {
                Some(libc::EINTR) => continue,
                Some(libc::EWOULDBLOCK) if exclusive => return Ok(None),
                // A removal holds it for a moment: wait, up to a limit.
                Some(libc::EWOULDBLOCK) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(pause);
                    pause = (pause * 2).min(std::time::Duration::from_millis(50));
                }
                Some(libc::EWOULDBLOCK) => {
                    return Err(std::io::Error::other(format!(
                        "{} stayed locked for {}s; another process holds it",
                        path.display(),
                        LOCK_WAIT.as_secs()
                    )))
                }
                _ => return Err(e),
            }
        }
        match std::fs::symlink_metadata(path) {
            Ok(now) if now.dev() == meta.dev() && now.ino() == meta.ino() => {
                return Ok(Some(file));
            }
            // Unlinked (or replaced) by a removal while we waited.
            _ => continue,
        }
    }
    Err(std::io::Error::other(format!(
        "could not lock {}",
        path.display()
    )))
}

/// Remove `root/name` and its lock file if nothing holds the lock. Returns
/// whether nothing did (and so the folder, if any, is gone). A folder that
/// is a symlink, not a folder, or another user's is left alone.
#[cfg(unix)]
fn remove_unused(root: &Path, name: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    // A folder left without its lock folder (as by a crash before it was
    // made) needs one to be removed; a lock folder that is a symlink or
    // another user's stops everything here.
    if crate::paths::owned_private_dir(&locks_dir(root)).is_err() {
        return false;
    }
    let lock_file = lock_path(root, name);
    let Ok(Some(held)) = lock(&lock_file, true) else {
        return false;
    };
    let dir = root.join(name);
    let ok = match std::fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(_) => false,
        Ok(m) => {
            // SAFETY: geteuid has no preconditions.
            let ours = m.file_type().is_dir() && m.uid() == unsafe { libc::geteuid() };
            // `remove_dir_all` doesn't follow symlinks inside the folder.
            ours && std::fs::remove_dir_all(&dir).is_ok()
        }
    };
    if ok {
        // Under the lock: a holder waiting on this file sees it unlinked
        // and opens a new one.
        let _ = std::fs::remove_file(&lock_file);
    }
    unlock(held);
    ok
}

/// Let go of a lock and close its file. Unlocked first, explicitly: a
/// process another thread is just starting has a copy of the descriptor
/// until it runs its program, and closing alone would leave the lock held
/// through that copy.
#[cfg(unix)]
fn unlock(f: std::fs::File) {
    use std::os::unix::io::AsRawFd;
    // SAFETY: flock on a descriptor `f` owns.
    unsafe {
        libc::flock(f.as_raw_fd(), libc::LOCK_UN);
    }
    drop(f);
}

#[cfg(all(test, unix))]
#[path = "tmp_tests.rs"]
mod tests;
