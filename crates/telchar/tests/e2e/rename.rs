//! REMOVE-IN-1.1 (D76): this whole file goes in 1.1.0.
//!
//! The rename from CodeSmith (D76), through the real binary: a 0.8 home's
//! folders move on the first run (with one summary), `CODESMITH_*`
//! variables are read once with a warning, and a repository's
//! `.codesmith/` folder is read with a notice once per project.

use crate::harness::{Env, Out, BIN};
use std::path::Path;
use std::process::Stdio;

/// The binary with this world's variables, but the default config folder
/// and session database (`$XDG_CONFIG_HOME/telchar`, the data folder's
/// `telchar.db`), as an install without overrides has them, plus `extra`.
async fn run_plain(e: &Env, args: &[&str], extra: &[(&str, &str)]) -> Out {
    let mut c = tokio::process::Command::new(BIN);
    c.args(args)
        .current_dir(&e.project)
        .env_clear()
        .envs(
            e.vars()
                .into_iter()
                .filter(|(k, _)| k != "TELCHAR_CONFIG_DIR" && k != "TELCHAR_DB"),
        )
        .envs(extra.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    crate::harness::finish(c.spawn().unwrap()).await
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A CodeSmith 0.8 home: its config folder and data folder.
fn old_home(e: &Env) {
    // The harness's own data folder stands for a fresh one here.
    std::fs::remove_dir_all(e.data.join("telchar")).unwrap();
    write(
        &e.home.join(".config/codesmith/codesmith.json"),
        r#"{"model": "old/test-model"}"#,
    );
    write(&e.data.join("codesmith/codesmith.db"), "");
    write(&e.data.join("codesmith/auth.json"), r#"{"old": "key"}"#);
    write(&e.data.join("codesmith/remote-key"), "machine key");
}

/// The summary on stderr wraps at the terminal's width ($COLUMNS when
/// stderr isn't a terminal), bullets hanging under their text.
#[tokio::test]
async fn the_summary_wraps_at_the_terminal_width() {
    let e = Env::new();
    old_home(&e);
    let out = run_plain(&e, &["debug", "paths"], &[("COLUMNS", "40")]).await;
    out.ok();
    let start = out
        .stderr
        .find("CodeSmith is now Telchar")
        .expect("summary");
    let summary = &out.stderr[start..];
    let summary = &summary[..summary.find("~/.cache/codesmith").expect("whole")];
    for l in summary.lines() {
        assert!(l.chars().count() <= 40, "{l:?}\n{}", out.both());
    }
    assert!(summary.contains("\n    "), "a bullet wrapped: {summary}");
    assert!(summary.contains("\nChange by hand\n"), "{summary}");
}

#[tokio::test]
async fn a_codesmith_home_moves_on_the_first_run_with_one_summary() {
    let e = Env::new();
    old_home(&e);
    let out = run_plain(&e, &["debug", "config"], &[]).await;
    out.ok();
    // Moved before the config was read.
    assert!(
        out.stdout.contains("model: old/test-model"),
        "{}",
        out.both()
    );
    // In sections, paths under the home folder shown with ~, and no line
    // wider than the cap.
    assert!(
        out.stderr.contains(
            "CodeSmith is now Telchar\n\nMoved\n  - ~/.config/codesmith → ~/.config/telchar\n"
        ),
        "{}",
        out.both()
    );
    for section in ["\nChange by hand\n", "\nSafe to delete\n"] {
        assert!(out.stderr.contains(section), "{}", out.both());
    }
    assert!(!out.stderr.contains("\nNot moved\n"), "{}", out.both());
    assert!(
        out.stderr.lines().all(|l| l.chars().count() <= 100),
        "{}",
        out.both()
    );
    assert!(
        out.stderr.contains("git mv .codesmith .telchar"),
        "{}",
        out.both()
    );
    let config = e.home.join(".config/telchar");
    assert!(config.join("telchar.json").is_file());
    assert!(!e.home.join(".config/codesmith").exists());
    assert_eq!(
        std::fs::read_to_string(e.data.join("telchar/auth.json")).unwrap(),
        r#"{"old": "key"}"#
    );
    assert!(e.data.join("telchar/telchar.db").exists());
    assert!(e.data.join("telchar/remote-key").exists());
    assert!(!e.data.join("codesmith").exists());
    // The home's `.telchar`, another tool's, was never made.
    assert!(!e.home.join(".telchar").exists());
    // Once: the next run says nothing about it.
    let out = run_plain(&e, &["debug", "config"], &[]).await;
    out.ok();
    assert!(!out.stderr.contains("CodeSmith"), "{}", out.both());
    assert!(
        out.stdout.contains("model: old/test-model"),
        "{}",
        out.both()
    );
}

#[tokio::test]
async fn old_variables_are_read_with_a_warning_shown_once() {
    let e = Env::new();
    let old = [("CODESMITH_CONFIG_CONTENT", r#"{"model": "env/test-model"}"#)];
    let out = run_plain(&e, &["debug", "config"], &old).await;
    out.ok();
    assert!(
        out.stdout.contains("model: env/test-model"),
        "{}",
        out.both()
    );
    assert!(
        out.stderr
            .contains("CODESMITH_CONFIG_CONTENT (as TELCHAR_CONFIG_CONTENT)"),
        "{}",
        out.both()
    );
    assert!(out.stderr.contains("from 1.1"), "{}", out.both());
    // Still read, but not warned about again.
    let out = run_plain(&e, &["debug", "config"], &old).await;
    out.ok();
    assert!(
        out.stdout.contains("model: env/test-model"),
        "{}",
        out.both()
    );
    assert!(!out.stderr.contains("CODESMITH"), "{}", out.both());
    // The new name wins, and the old one is named as ignored.
    let both = [
        old[0],
        ("TELCHAR_CONFIG_CONTENT", r#"{"model": "new/test-model"}"#),
        ("CODESMITH_OTHER", "1"),
    ];
    let out = run_plain(&e, &["debug", "config"], &both).await;
    out.ok();
    assert!(
        out.stdout.contains("model: new/test-model"),
        "{}",
        out.both()
    );
    assert!(
        out.stderr
            .contains("Ignored: CODESMITH_CONFIG_CONTENT (TELCHAR_CONFIG_CONTENT is set)"),
        "{}",
        out.both()
    );
}

#[tokio::test]
async fn a_repositorys_old_folder_is_read_with_a_notice_once_per_project() {
    let e = Env::new();
    e.write(
        ".codesmith/commands/legacy.md",
        "---\ndescription: From the old folder\n---\nDo the old thing.\n",
    );
    let out = e.run(&["commands"]).await;
    out.ok();
    assert!(out.stdout.contains("/legacy"), "{}", out.both());
    assert!(
        out.stderr.contains("has a .codesmith/ folder")
            && out.stderr.contains("git mv .codesmith .telchar"),
        "{}",
        out.both()
    );
    let out = e.run(&["commands"]).await;
    out.ok();
    assert!(out.stdout.contains("/legacy"), "{}", out.both());
    assert!(!out.stderr.contains(".codesmith"), "{}", out.both());
    // Renamed as the notice says: read from the new folder, no notice.
    std::fs::rename(e.path(".codesmith"), e.path(".telchar")).unwrap();
    let out = e.run(&["commands"]).await;
    out.ok();
    assert!(out.stdout.contains("/legacy"), "{}", out.both());
    assert!(out.stderr.is_empty(), "{}", out.both());
}

#[tokio::test]
async fn telchar_version_says_telchar() {
    let e = Env::new();
    let out = e.run(&["--version"]).await;
    out.ok();
    assert!(
        out.stdout
            .starts_with(&format!("telchar {}", env!("CARGO_PKG_VERSION"))),
        "{}",
        out.both()
    );
}

/// Regression: a data folder that couldn't be moved (here locked with
/// `chflags uchg`) was left behind while the next write started a new,
/// empty Telchar folder, splitting logins and sessions. Now the old folder
/// is used where it is, the failure is shown every run, and nothing new is
/// made until the move succeeds.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_data_folder_that_cant_move_is_used_where_it_is() {
    struct Unlock(std::path::PathBuf);
    impl Drop for Unlock {
        fn drop(&mut self) {
            let _ = std::process::Command::new("chflags")
                .arg("nouchg")
                .arg(&self.0)
                .status();
        }
    }
    let e = Env::new();
    old_home(&e);
    let old = e.data.join("codesmith");
    let ok = std::process::Command::new("chflags")
        .arg("uchg")
        .arg(&old)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        eprintln!("skipped: chflags failed");
        return;
    }
    let unlock = Unlock(old.clone());
    for args in [
        &["debug", "paths"][..],
        &["session", "list"],
        &["debug", "paths"],
    ] {
        let out = run_plain(&e, args, &[]).await;
        assert!(out.stderr.contains("uses it where it is"), "{}", out.both());
        assert!(!out.stderr.contains("is not used"), "{}", out.both());
        if args[0] == "debug" {
            out.ok();
            let data = format!("data    {}", old.display());
            assert!(out.stdout.contains(&data), "{}", out.both());
            assert!(out.stdout.contains("codesmith.db"), "{}", out.both());
        }
        assert!(!e.data.join("telchar").exists(), "{}", out.both());
    }
    drop(unlock);
    let out = run_plain(&e, &["debug", "paths"], &[]).await;
    out.ok();
    assert!(out.stderr.contains("\nMoved\n"), "{}", out.both());
    assert!(e.data.join("telchar/auth.json").exists());
    assert!(!old.exists());
}

/// A config folder that's a symlink (dotfiles) is read where it points,
/// old names included, so its settings and denies still apply; the notice
/// shows every run while the link is there.
#[tokio::test]
async fn a_symlinked_config_folder_is_read_through_the_link() {
    let e = Env::new();
    let dotfiles = e.root.join("dotfiles");
    write(
        &dotfiles.join("codesmith.json"),
        r#"{"model": "link/test-model"}"#,
    );
    std::fs::create_dir_all(e.home.join(".config")).unwrap();
    std::os::unix::fs::symlink(&dotfiles, e.home.join(".config/codesmith")).unwrap();
    for _ in 0..2 {
        let out = run_plain(&e, &["debug", "config"], &[]).await;
        out.ok();
        assert!(
            out.stdout.contains("model: link/test-model"),
            "{}",
            out.both()
        );
        assert!(
            out.stderr.contains("read where it points"),
            "{}",
            out.both()
        );
    }
    assert!(!e.home.join(".config/telchar").exists());
    assert!(!dotfiles.join("telchar.json").exists());
}
