//! The session temp folders' holds, removal and sweep, each in a root of
//! its own (never the real one).

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A fresh root in a temp folder of the test's own.
fn fresh() -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap().join("codesmith-sandbox-t");
    (t, root)
}

fn lock_of(root: &Path, id: &str) -> PathBuf {
    locks_dir(root).join(format!("{}.lock", folder_name(id)))
}

#[test]
fn a_hold_keeps_the_folder_and_letting_go_removes_it() {
    let (_t, root) = fresh();
    let h = hold_in(&root, "ses_1").unwrap();
    let dir = session_tmp_in(&root, "ses_1").unwrap();
    assert_eq!(dir, h.dir());
    std::fs::write(dir.join("f"), "x").unwrap();
    std::fs::create_dir_all(dir.join("deep/er")).unwrap();
    assert!(sweep_in(&root).is_empty(), "a held folder was swept");
    assert!(dir.join("f").exists());
    drop(h);
    assert!(!dir.exists(), "letting go left the folder");
    assert!(!lock_of(&root, "ses_1").exists(), "its lock file stayed");
    // The root itself stays, and holding again works.
    assert!(root.is_dir());
    let h = hold_in(&root, "ses_1").unwrap();
    assert!(session_tmp_in(&root, "ses_1").unwrap().is_dir());
    drop(h);
}

#[test]
fn two_holders_keep_it_until_the_last_lets_go() {
    let (_t, root) = fresh();
    let a = hold_in(&root, "s").unwrap();
    let b = hold_in(&root, "s").unwrap();
    let dir = session_tmp_in(&root, "s").unwrap();
    std::fs::write(dir.join("f"), "x").unwrap();
    drop(a);
    assert!(dir.join("f").exists(), "removed while another held it");
    assert!(sweep_in(&root).is_empty());
    drop(b);
    assert!(!dir.exists());
}

fn perl() -> Option<&'static str> {
    ["/usr/bin/perl", "/bin/perl"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
}

/// Another process holding the lock (as another CodeSmith process would),
/// once it says it holds it.
fn holder(perl: &str, lock: &Path) -> std::process::Child {
    use std::io::BufRead;
    let mut c = std::process::Command::new(perl)
        .args([
            "-e",
            r#"use Fcntl qw(:flock); open(my $f, ">>", $ARGV[0]) or die "open: $!"; flock($f, LOCK_SH) or die "flock: $!"; $| = 1; print "held\n"; <STDIN>;"#,
        ])
        .arg(lock)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(c.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line, "held\n");
    c
}

#[test]
fn another_process_holding_it_keeps_it_and_a_crash_leaves_it_to_the_sweep() {
    let Some(perl) = perl() else { return };
    let (_t, root) = fresh();
    // This process makes it, then lets go while another still holds it.
    let mine = hold_in(&root, "shared").unwrap();
    let dir = session_tmp_in(&root, "shared").unwrap();
    std::fs::write(dir.join("f"), "x").unwrap();
    let mut other = holder(perl, &lock_of(&root, "shared"));
    drop(mine);
    assert!(
        dir.join("f").exists(),
        "removed while another process held it"
    );
    assert!(sweep_in(&root).is_empty(), "a live folder was swept");
    // The other process crashes: its lock goes with it, the folder stays
    // until a sweep (the next process's start).
    other.kill().unwrap();
    other.wait().unwrap();
    assert!(dir.exists());
    assert_eq!(sweep_in(&root), vec![dir.clone()]);
    assert!(!dir.exists());
    assert!(!lock_of(&root, "shared").exists());
}

#[test]
fn a_restart_sweeps_folders_left_without_a_lock() {
    let (_t, root) = fresh();
    // As an older build, or a crash before the lock file was made, leaves.
    let dir = session_tmp_in(&root, "left").unwrap();
    std::fs::write(dir.join("f"), "x").unwrap();
    // A lock file whose folder is gone.
    std::fs::create_dir_all(locks_dir(&root)).unwrap();
    std::fs::write(lock_of(&root, "gone"), "").unwrap();
    let live = hold_in(&root, "live").unwrap();
    let live_dir = session_tmp_in(&root, "live").unwrap();
    assert_eq!(sweep_in(&root), vec![dir.clone()]);
    assert!(!dir.exists());
    assert!(!lock_of(&root, "gone").exists());
    assert!(live_dir.is_dir(), "the live folder was swept");
    drop(live);
}

#[test]
fn the_sweep_never_follows_a_symlink_or_leaves_the_root() {
    let (t, root) = fresh();
    let outside = t.path().canonicalize().unwrap().join("outside");
    std::fs::create_dir_all(outside.join("sub")).unwrap();
    std::fs::write(outside.join("precious"), "keep").unwrap();
    std::fs::write(outside.join("sub/precious"), "keep").unwrap();
    crate::paths::owned_private_dir(&root).unwrap();
    // An entry in the root that is a symlink, with a session folder's name.
    std::os::unix::fs::symlink(&outside, root.join("evil")).unwrap();
    // A session folder with symlinks out (to a folder and to a file).
    let dir = session_tmp_in(&root, "ses").unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
    std::os::unix::fs::symlink(outside.join("precious"), dir.join("file-link")).unwrap();
    std::fs::create_dir_all(dir.join("nested")).unwrap();
    std::os::unix::fs::symlink(outside.join("sub"), dir.join("nested/link")).unwrap();
    // A name no session folder has, and a plain file with a folder's name.
    std::fs::create_dir_all(root.join("not.ours")).unwrap();
    std::fs::write(root.join("not.ours/f"), "x").unwrap();
    std::fs::write(root.join("plainfile"), "x").unwrap();
    let removed = sweep_in(&root);
    assert_eq!(removed, vec![dir.clone()]);
    assert!(!dir.exists());
    assert_eq!(
        std::fs::read_to_string(outside.join("precious")).unwrap(),
        "keep"
    );
    assert_eq!(
        std::fs::read_to_string(outside.join("sub/precious")).unwrap(),
        "keep"
    );
    assert!(std::fs::symlink_metadata(root.join("evil"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(root.join("not.ours/f").exists());
    assert!(root.join("plainfile").exists());
    // Holding a symlinked entry's name refuses to make the folder there.
    let h = hold_in(&root, "evil").unwrap();
    assert!(session_tmp_in(&root, "evil").is_err());
    drop(h);
    assert!(outside.join("precious").exists());
}

#[test]
fn a_root_that_is_a_symlink_is_never_used_or_swept() {
    let (t, _) = fresh();
    let base = t.path().canonicalize().unwrap();
    let real = base.join("real");
    std::fs::create_dir_all(real.join("ses")).unwrap();
    std::fs::write(real.join("ses/f"), "x").unwrap();
    let link = base.join("codesmith-sandbox-link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(sweep_in(&link).is_empty());
    assert!(real.join("ses/f").exists());
    assert!(hold_in(&link, "ses").is_err());
    assert!(session_tmp_in(&link, "ses").is_err());
    assert!(real.join("ses/f").exists());
}

#[test]
fn a_lock_file_that_is_a_symlink_is_refused() {
    let (t, root) = fresh();
    let target = t.path().canonicalize().unwrap().join("target");
    std::fs::write(&target, "keep").unwrap();
    let dir = session_tmp_in(&root, "ses").unwrap();
    std::fs::create_dir_all(locks_dir(&root)).unwrap();
    std::os::unix::fs::symlink(&target, lock_of(&root, "ses")).unwrap();
    assert!(hold_in(&root, "ses").is_err());
    // Not knowing whether it is used, the sweep leaves it.
    assert!(sweep_in(&root).is_empty());
    assert!(dir.is_dir());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
}

#[test]
fn missing_folders_and_roots_are_fine() {
    let (_t, root) = fresh();
    assert!(sweep_in(&root).is_empty());
    assert!(!root.exists(), "a sweep made the root");
    // Held, never made, let go.
    let h = hold_in(&root, "never").unwrap();
    drop(h);
    assert!(!root.join("never").exists());
    assert!(!lock_of(&root, "never").exists());
    // Made, removed by someone else, let go.
    let h = hold_in(&root, "x").unwrap();
    let dir = session_tmp_in(&root, "x").unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    drop(h);
    assert!(!lock_of(&root, "x").exists());
}

#[test]
fn only_folders_in_the_root_are_held_for_a_tmpdir() {
    let (t, root) = fresh();
    let h = hold_in(&root, "ses").unwrap();
    let dir = session_tmp_in(&root, "ses").unwrap();
    drop(h);
    let dir_s = dir.display().to_string();
    let base = t.path().canonicalize().unwrap();
    let held = hold_tmpdir_in(&root, &format!("{dir_s}/")).expect("its own folder");
    assert_eq!(held.dir(), dir);
    for other in [
        base.join("elsewhere").display().to_string(),
        root.display().to_string(),
        format!("{}/.locks", root.display()),
        format!("{}/ses/sub", root.display()),
        format!("{}/a.b", root.display()),
        format!("{}/../ses", root.display()),
        "relative/ses".to_string(),
        String::new(),
        "/".to_string(),
    ] {
        assert!(hold_tmpdir_in(&root, &other).is_none(), "{other}");
    }
    drop(held);
}

/// A small deterministic generator, as the sandbox's other property tests
/// use.
struct Gen(u64);
impl Gen {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn folder_names_are_always_one_plain_name() {
    let pieces = [
        "a", "Z", "9", "-", "_", ".", "..", "/", "\\", " ", "\0", "\n", "é", "日本", "😀", "~",
        "*", "$(x)", "\u{202e}",
    ];
    let mut g = Gen(0x5eed_1234);
    for _ in 0..5000 {
        let n = (g.next() % 90) as usize;
        let s: String = (0..n)
            .map(|_| pieces[(g.next() % pieces.len() as u64) as usize])
            .collect();
        let name = folder_name(&s);
        assert!(is_folder_name(&name), "{s:?} -> {name:?}");
        assert!(name.len() <= 64);
        assert_eq!(name, folder_name(&s), "not stable");
        assert_eq!(Path::new(&name).components().count(), 1, "{name:?}");
    }
    assert_eq!(folder_name(""), "_");
    assert_eq!(folder_name("ses_01ABC-x"), "ses_01ABC-x");
}

#[test]
fn unicode_roots_and_session_ids() {
    let t = tempfile::tempdir().unwrap();
    let root = t
        .path()
        .canonicalize()
        .unwrap()
        .join("tmp-ünï 日本")
        .join("codesmith-sandbox-t");
    let h = hold_in(&root, "séance-日本/../x").unwrap();
    let dir = session_tmp_in(&root, "séance-日本/../x").unwrap();
    assert!(dir.starts_with(&root));
    assert_eq!(dir.file_name().unwrap(), "s_ance-______x");
    std::fs::write(dir.join("ünï"), "x").unwrap();
    assert!(hold_tmpdir_in(&root, &dir.display().to_string()).is_some());
    drop(h);
    assert!(!dir.exists());
}

/// Holders and sweeps racing, across sessions shared by several holders:
/// a folder never goes while one of its holders holds it, and none is
/// left once every holder has let go.
#[test]
fn holders_and_sweeps_race_without_losing_a_live_folder() {
    let (_t, root) = fresh();
    crate::paths::owned_private_dir(&root).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let sweeper = {
        let (root, stop) = (root.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut sweeps = 0u32;
            while !stop.load(Ordering::SeqCst) {
                sweep_in(&root);
                sweeps += 1;
            }
            sweeps
        })
    };
    let workers: Vec<_> = (0..8)
        .map(|w| {
            let root = root.clone();
            std::thread::spawn(move || {
                for i in 0..60 {
                    let id = format!("s{}", (w + i) % 3);
                    let h = hold_in(&root, &id).unwrap();
                    let dir = session_tmp_in(&root, &id).unwrap();
                    let mark = dir.join(format!("w{w}-{i}"));
                    std::fs::write(&mark, "x").unwrap();
                    for _ in 0..3 {
                        std::thread::yield_now();
                        assert!(mark.exists(), "{mark:?} went while held");
                    }
                    std::fs::remove_file(&mark).unwrap();
                    drop(h);
                }
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    stop.store(true, Ordering::SeqCst);
    assert!(sweeper.join().unwrap() > 0);
    sweep_in(&root);
    let left: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .filter(|n| n != ".locks")
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// A process another thread starts has a copy of every descriptor until it
/// runs its program: letting go still removes the folder (the lock is
/// released explicitly, not just closed).
#[test]
fn letting_go_removes_it_while_other_threads_start_processes() {
    let (_t, root) = fresh();
    let stop = Arc::new(AtomicBool::new(false));
    let started = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let spawner = {
        let (stop, started) = (stop.clone(), started.clone());
        std::thread::spawn(move || {
            let mut n = 0u32;
            while !stop.load(Ordering::SeqCst) {
                started.fetch_add(1, Ordering::SeqCst);
                let _ = std::process::Command::new("/bin/sh")
                    .args(["-c", "exit 0"])
                    .status();
                n += 1;
            }
            n
        })
    };
    // Rounds only count once the other thread is starting processes (on
    // a busy machine it may not have been scheduled yet).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while started.load(Ordering::SeqCst) == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the spawner never ran"
        );
        std::thread::yield_now();
    }
    for i in 0..100 {
        let id = format!("f{i}");
        let h = hold_in(&root, &id).unwrap();
        let dir = session_tmp_in(&root, &id).unwrap();
        drop(h);
        assert!(!dir.exists(), "round {i}: letting go left the folder");
    }
    stop.store(true, Ordering::SeqCst);
    assert!(spawner.join().unwrap() > 0);
}
