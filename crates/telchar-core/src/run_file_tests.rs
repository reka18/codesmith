//! D77: `run -f` files are taken once, checked through the handle, and
//! read through it.

use super::*;

fn dir() -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().canonicalize().unwrap();
    (t, p)
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn open(_: &[String]) -> bool {
    false
}

fn get(cwd: &Path, p: &str) -> Result<Checked, Refused> {
    take(cwd, Path::new(p), &open)
}

fn why(r: Result<Checked, Refused>) -> String {
    r.expect_err("refused").why
}

#[test]
fn a_readable_file_is_read_by_any_name() {
    let (_t, d) = dir();
    write(&d.join("brief.md"), "the brief");
    let c = take(Path::new("/"), &d.join("brief.md"), &open).unwrap();
    assert_eq!(c.bytes, b"the brief");
    assert_eq!(c.given, d.join("brief.md"));
    std::fs::create_dir(d.join("sub")).unwrap();
    let c = get(&d.join("sub"), "./../brief.md").unwrap();
    assert_eq!(c.bytes, b"the brief");
    assert_eq!(c.given, PathBuf::from("./../brief.md"));
    for name in ["empty", "naïve brief ✓.md", "a*b?.md", " lead", "x\ny"] {
        write(&d.join(name), "");
        assert!(get(&d, name).unwrap().bytes.is_empty(), "{name}");
    }
}

#[test]
fn what_cant_be_read_is_refused_with_the_reason() {
    let (_t, d) = dir();
    assert!(why(get(&d, "nope.md")).contains("no such file"));
    assert!(why(get(&d, "")).contains("empty"));
    std::fs::create_dir(d.join("folder")).unwrap();
    assert!(why(get(&d, "folder")).contains("it's a folder"));
    let e = get(&d, "nope.md").unwrap_err().to_string();
    assert!(e.starts_with("can't read the attachment nope.md: "), "{e}");
    assert!(e.contains("The run stops here"), "{e}");
}

#[cfg(unix)]
#[test]
fn a_symlink_is_followed_and_its_target_checked() {
    let (_t, d) = dir();
    write(&d.join("plain.md"), "plain");
    std::fs::create_dir(d.join("folder")).unwrap();
    std::os::unix::fs::symlink(d.join("plain.md"), d.join("to-plain")).unwrap();
    std::os::unix::fs::symlink(d.join("folder"), d.join("to-folder")).unwrap();
    std::os::unix::fs::symlink(d.join("gone"), d.join("dangling")).unwrap();
    assert_eq!(get(&d, "to-plain").unwrap().bytes, b"plain");
    assert!(why(get(&d, "to-folder")).contains("folder"));
    assert!(why(get(&d, "dangling")).contains("no such file"));
}

#[cfg(unix)]
#[test]
fn the_guard_judges_the_path_as_given_and_where_it_leads() {
    let (_t, d) = dir();
    write(&d.join("keys/id"), "PRIVATE");
    std::os::unix::fs::symlink(d.join("keys/id"), d.join("innocent")).unwrap();
    let key = d.join("keys/id").display().to_string();
    let seen = std::cell::RefCell::new(Vec::new());
    let guard = |names: &[String]| {
        seen.borrow_mut().push(names.to_vec());
        names.contains(&key)
    };
    let e = take(&d, Path::new("innocent"), &guard).unwrap_err();
    assert_eq!(e.why, GUARDED);
    assert_eq!(
        seen.borrow().last().unwrap(),
        &vec![d.join("innocent").display().to_string(), key.clone()]
    );
    assert_eq!(why(take(&d, Path::new("keys/id"), &guard)), GUARDED);
}

#[cfg(unix)]
#[test]
fn a_fifo_or_device_is_refused_without_waiting_on_it() {
    let (_t, d) = dir();
    let c = std::ffi::CString::new(d.join("pipe").display().to_string()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert!(why(get(&d, "pipe")).contains("isn't a regular file"));
    std::os::unix::fs::symlink(d.join("pipe"), d.join("to-pipe")).unwrap();
    assert!(why(get(&d, "to-pipe")).contains("isn't a regular file"));
    assert!(why(get(&d, "/dev/null")).contains("isn't a regular file"));
}

#[cfg(unix)]
#[test]
fn a_file_this_user_cant_read_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return; // root reads anything
    }
    let (_t, d) = dir();
    let p = d.join("locked.md");
    write(&p, "locked");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(why(get(&d, "locked.md")).contains("permission denied"));
}

#[test]
fn a_file_over_the_limit_is_refused_and_one_at_it_is_read() {
    let (_t, d) = dir();
    // Sparse: no disk is used.
    std::fs::File::create(d.join("at"))
        .unwrap()
        .set_len(MAX_BYTES)
        .unwrap();
    std::fs::File::create(d.join("over"))
        .unwrap()
        .set_len(MAX_BYTES + 1)
        .unwrap();
    assert_eq!(get(&d, "at").unwrap().bytes.len() as u64, MAX_BYTES);
    assert!(why(get(&d, "over")).contains("over the 20971520 bytes"));
}

/// The race a review found: the path switched to another file after it
/// was opened. Whatever it now leads to (a key, a FIFO, another file, a
/// file grown past the limit), nothing but the opened file is read, and a
/// switched path is refused.
#[cfg(unix)]
#[test]
fn a_path_switched_while_it_is_checked_is_refused() {
    let (_t, d) = dir();
    write(&d.join("plain.md"), "plain");
    write(&d.join("keys/id"), "PRIVATE");
    let c = std::ffi::CString::new(d.join("pipe").display().to_string()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let key = d.join("keys/id").display().to_string();
    let guard = |names: &[String]| names.contains(&key);
    for target in ["keys/id", "pipe", "plain.md"] {
        let link = d.join("link");
        let _ = std::fs::remove_file(&link);
        // Opened as another file, then switched to `target`.
        write(&d.join("first.md"), "first");
        std::os::unix::fs::symlink(d.join("first.md"), &link).unwrap();
        let mut swap = || {
            std::fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(d.join(target), &link).unwrap();
        };
        let e = take_with(&d, Path::new("link"), &guard, &mut swap).unwrap_err();
        assert_eq!(e.why, CHANGED, "{target}");
    }
    // The file itself replaced (a new inode at the same path).
    let mut replace = || {
        std::fs::remove_file(d.join("plain.md")).unwrap();
        write(&d.join("plain.md"), "other");
    };
    let e = take_with(&d, Path::new("plain.md"), &guard, &mut replace).unwrap_err();
    assert_eq!(e.why, CHANGED);
    // Grown past the limit after the size was read: what's read is capped.
    write(&d.join("grows"), "x");
    let mut grow = || {
        std::fs::OpenOptions::new()
            .write(true)
            .open(d.join("grows"))
            .unwrap()
            .set_len(MAX_BYTES + 10)
            .unwrap();
    };
    let e = take_with(&d, Path::new("grows"), &guard, &mut grow).unwrap_err();
    assert!(e.why.contains("over the"), "{}", e.why);
}

/// Bounded property: whatever path is built from these pieces, `take`
/// reads exactly when the system opens it as a regular file, and then
/// reads that file's bytes.
#[cfg(unix)]
#[test]
fn property_take_reads_the_file_the_system_opens() {
    let (_t, d) = dir();
    write(&d.join("a/x.md"), "x");
    write(&d.join("b/c/z.md"), "z");
    std::os::unix::fs::symlink(d.join("b/c"), d.join("a/lc")).unwrap();
    std::os::unix::fs::symlink(d.join("b/c/z.md"), d.join("a/lz")).unwrap();
    std::os::unix::fs::symlink(d.join("nowhere"), d.join("a/ln")).unwrap();
    let pieces = [
        "a", "b", "c", "..", ".", "lc", "lz", "ln", "x.md", "z.md", "*", "",
    ];
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut read = 0;
    for _ in 0..2000 {
        let n = 1 + (next() % 5) as usize;
        let rel: Vec<&str> = (0..n)
            .map(|_| pieces[(next() % pieces.len() as u64) as usize])
            .collect();
        let rel = rel.join("/");
        let is_file = std::fs::metadata(d.join(&rel)).is_ok_and(|m| m.is_file());
        let got = get(&d, &rel);
        assert_eq!(got.is_ok(), is_file, "{rel}: {got:?}");
        if let Ok(c) = got {
            read += 1;
            assert_eq!(c.bytes, std::fs::read(d.join(&rel)).unwrap(), "{rel}");
        }
    }
    assert!(read > 0);
}
