//! Tests for finding Telchar's own tmux (D92).

use super::*;
use std::path::Path;

#[test]
fn it_lives_in_libexec_beside_the_binary() {
    assert_eq!(
        installed_path(Path::new("/home/me/.local/bin/telchar")).unwrap(),
        Path::new("/home/me/.local/libexec/telchar/tmux")
    );
    assert_eq!(
        installed_path(Path::new("/opt/homebrew/Cellar/telchar/1.0.0/bin/telchar")).unwrap(),
        Path::new("/opt/homebrew/Cellar/telchar/1.0.0/libexec/telchar/tmux")
    );
    assert_eq!(
        installed_path(Path::new("/usr/bin/telchar")).unwrap(),
        Path::new("/usr/libexec/telchar/tmux")
    );
    assert_eq!(installed_path(Path::new("telchar")), None);
}

#[cfg(unix)]
#[test]
fn only_a_file_of_ours_that_nobody_else_can_write_is_run() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("tmux");
    std::fs::write(&p, b"#!/bin/sh\n").unwrap();
    let mode = |m: u32| std::fs::set_permissions(&p, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o755);
    assert_eq!(trusted(&p), Ok(()));
    mode(0o700);
    assert_eq!(trusted(&p), Ok(()));
    mode(0o775);
    assert_eq!(trusted(&p).unwrap_err(), "writable by others");
    mode(0o757);
    assert_eq!(trusted(&p).unwrap_err(), "writable by others");
    mode(0o644);
    assert_eq!(trusted(&p).unwrap_err(), "not executable");
    assert_eq!(trusted(d.path()).unwrap_err(), "not a file");
    assert!(trusted(&d.path().join("missing")).is_err());
    // A symlink is judged by what it points at.
    mode(0o755);
    let l = d.path().join("link");
    std::os::unix::fs::symlink(&p, &l).unwrap();
    assert_eq!(trusted(&l), Ok(()));
    mode(0o777);
    assert!(trusted(&l).is_err());
}
