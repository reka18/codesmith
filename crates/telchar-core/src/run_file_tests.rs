//! D77: `run -f` files are checked before anything is sent.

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

fn why(r: Result<u64, Refused>) -> String {
    r.expect_err("refused").why
}

#[test]
fn a_readable_file_passes_by_any_name() {
    let (_t, d) = dir();
    write(&d.join("brief.md"), "the brief");
    assert_eq!(check(Path::new("/"), &d.join("brief.md")).unwrap(), 9);
    std::fs::create_dir(d.join("sub")).unwrap();
    assert_eq!(
        check(&d.join("sub"), Path::new("./../brief.md")).unwrap(),
        9
    );
    for name in ["empty", "naïve brief ✓.md", "a*b?.md", " lead", "x\ny"] {
        write(&d.join(name), "");
        assert_eq!(check(&d, Path::new(name)).unwrap(), 0, "{name}");
    }
}

#[test]
fn what_cant_be_read_is_refused_with_the_reason() {
    let (_t, d) = dir();
    assert!(why(check(&d, Path::new("nope.md"))).contains("no such file"));
    assert!(why(check(&d, Path::new(""))).contains("empty"));
    std::fs::create_dir(d.join("folder")).unwrap();
    assert!(why(check(&d, Path::new("folder"))).contains("it's a folder"));
    // Named as given, and says the run stops.
    let e = check(&d, Path::new("nope.md")).unwrap_err().to_string();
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
    assert_eq!(check(&d, Path::new("to-plain")).unwrap(), 5);
    assert!(why(check(&d, Path::new("to-folder"))).contains("folder"));
    assert!(why(check(&d, Path::new("dangling"))).contains("no such file"));
    // The guards judge it by where it leads, too.
    let n = names(&d, Path::new("to-plain"));
    assert_eq!(
        n,
        vec![
            d.join("to-plain").display().to_string(),
            d.join("plain.md").display().to_string()
        ]
    );
    assert_eq!(names(&d, Path::new("plain.md")).len(), 1);
}

#[cfg(unix)]
#[test]
fn a_fifo_is_refused_without_waiting_on_it() {
    let (_t, d) = dir();
    let c = std::ffi::CString::new(d.join("pipe").display().to_string()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert!(why(check(&d, Path::new("pipe"))).contains("isn't a regular file"));
    std::os::unix::fs::symlink(d.join("pipe"), d.join("to-pipe")).unwrap();
    assert!(why(check(&d, Path::new("to-pipe"))).contains("isn't a regular file"));
    assert!(why(check(&d, Path::new("/dev/null"))).contains("isn't a regular file"));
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
    assert!(why(check(&d, Path::new("locked.md"))).contains("permission denied"));
}

#[test]
fn a_file_over_the_limit_is_refused_and_one_at_it_passes() {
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
    assert_eq!(check(&d, Path::new("at")).unwrap(), MAX_BYTES);
    assert!(why(check(&d, Path::new("over"))).contains("over the 20971520 bytes"));
}

/// Bounded property: whatever path is built from these pieces, `check`
/// passes exactly when the system opens it as a regular file within the
/// limit, and the guards' names always include where it really leads.
#[cfg(unix)]
#[test]
fn property_check_agrees_with_the_file_it_opens() {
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
    let mut passed = 0;
    for _ in 0..2000 {
        let n = 1 + (next() % 5) as usize;
        let rel: Vec<&str> = (0..n)
            .map(|_| pieces[(next() % pieces.len() as u64) as usize])
            .collect();
        let rel = rel.join("/");
        let is_file = std::fs::metadata(d.join(&rel)).is_ok_and(|m| m.is_file());
        assert_eq!(check(&d, Path::new(&rel)).is_ok(), is_file, "{rel}");
        if is_file {
            passed += 1;
            let real = std::fs::canonicalize(d.join(&rel)).unwrap();
            assert!(
                names(&d, Path::new(&rel)).contains(&real.display().to_string()),
                "{rel}"
            );
        }
    }
    assert!(passed > 0);
}
