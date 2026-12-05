//! The upgrade from CodeSmith 0.8 (D76, D104): the one-time move of its
//! folders and files, and the messages for old names no longer read
//! (variables, a repository's old folder, rules naming the old tool). Every
//! test works in its own temporary folder: never the real config, data
//! folder or keychain.

use super::*;
use std::fs;
use std::path::{Path, PathBuf};

/// A home with XDG-style config and data roots, and the plan for it.
struct Home {
    _d: tempfile::TempDir,
    root: PathBuf,
}

impl Home {
    fn new() -> Home {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        fs::create_dir_all(root.join(".config")).unwrap();
        fs::create_dir_all(root.join(".local/share")).unwrap();
        Home { _d: d, root }
    }
    fn p(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }
    fn plan(&self) -> Plan {
        Plan {
            config: Some(Place::beside(&self.p(".config/telchar"))),
            config_dir: self.p(".config/telchar"),
            data: Place::beside(&self.p(".local/share/telchar")),
            db: None,
            home: Some(self.root.clone()),
        }
    }
    fn write(&self, rel: &str, text: &str) {
        let p = self.p(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }
    fn has(&self, rel: &str) -> bool {
        fs::symlink_metadata(self.p(rel)).is_ok()
    }
    /// A CodeSmith 0.8 install's folders, with everything that holds a
    /// login or a pairing.
    fn old_install(&self) {
        self.write(
            ".config/codesmith/codesmith.json",
            r#"{"model": "test/test-model"}"#,
        );
        self.write(".config/codesmith/projects/work.jsonc", r#"{"path": "/w"}"#);
        self.write(".config/codesmith/commands/hi.md", "hi");
        self.write(".local/share/codesmith/codesmith.db", "db");
        self.write(".local/share/codesmith/codesmith.db-wal", "wal");
        self.write(".local/share/codesmith/codesmith.db-shm", "shm");
        self.write(".local/share/codesmith/auth.json", r#"{"test": "key"}"#);
        self.write(".local/share/codesmith/mcp-auth.json", "{}");
        self.write(".local/share/codesmith/remote-key", "machine key");
        self.write(".local/share/codesmith/remote.db", "pairings");
        self.write(".local/share/codesmith/claude-agent/token", "t");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for f in ["auth.json", "remote-key"] {
                fs::set_permissions(
                    self.p(&format!(".local/share/codesmith/{f}")),
                    fs::Permissions::from_mode(0o600),
                )
                .unwrap();
            }
        }
    }
    /// What [`Home::old_install`] wrote, now under the new names.
    fn assert_migrated(&self) {
        assert!(!self.has(".config/codesmith") && !self.has(".local/share/codesmith"));
        assert_eq!(
            self.read(".config/telchar/telchar.json"),
            r#"{"model": "test/test-model"}"#
        );
        assert!(!self.has(".config/telchar/codesmith.json"));
        assert_eq!(
            self.read(".config/telchar/projects/work.jsonc"),
            r#"{"path": "/w"}"#
        );
        assert_eq!(self.read(".config/telchar/commands/hi.md"), "hi");
        for (f, text) in [
            ("telchar.db", "db"),
            ("telchar.db-wal", "wal"),
            ("telchar.db-shm", "shm"),
            ("auth.json", r#"{"test": "key"}"#),
            ("mcp-auth.json", "{}"),
            ("remote-key", "machine key"),
            ("remote.db", "pairings"),
            ("claude-agent/token", "t"),
        ] {
            assert_eq!(self.read(&format!(".local/share/telchar/{f}")), text, "{f}");
        }
        for f in ["codesmith.db", "codesmith.db-wal", "codesmith.db-shm"] {
            assert!(!self.has(&format!(".local/share/telchar/{f}")), "{f}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for f in ["auth.json", "remote-key"] {
                let m = fs::metadata(self.p(&format!(".local/share/telchar/{f}"))).unwrap();
                assert_eq!(m.permissions().mode() & 0o777, 0o600, "{f}");
            }
        }
        self.assert_no_leftovers();
    }
    fn assert_no_leftovers(&self) {
        for dir in [".config", ".local/share"] {
            for e in fs::read_dir(self.p(dir)).unwrap().flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                assert!(!n.starts_with(PARTIAL), "{dir}/{n} left behind");
            }
        }
        for dir in [".config/telchar", ".local/share/telchar"] {
            assert!(!self.has(&format!("{dir}/{MARKER}")), "{dir}: marker left");
        }
    }
}

fn names(v: &[(PathBuf, PathBuf)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| {
            let n = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
            (n(a), n(b))
        })
        .collect()
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

/// A rename that fails with EXDEV for folders, as across filesystems.
#[cfg(unix)]
fn cross_fs(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(from).is_ok_and(|m| m.is_dir()) {
        return Err(io::Error::from_raw_os_error(libc::EXDEV));
    }
    fs::rename(from, to)
}

#[test]
fn a_fresh_install_has_nothing_to_move_and_nothing_is_created() {
    let h = Home::new();
    let r = migrate(&h.plan(), &plain_rename);
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(summary(&r), None);
    assert!(!h.has(".config/telchar") && !h.has(".local/share/telchar"));
    assert_eq!(fs::read_dir(h.p(".config")).unwrap().count(), 0);
}

#[test]
fn an_old_install_moves_once_with_its_logins_and_pairings() {
    let h = Home::new();
    h.old_install();
    let r = migrate(&h.plan(), &plain_rename);
    assert!(r.failed.is_empty() && r.both.is_empty(), "{r:?}");
    assert_eq!(
        names(&r.moved),
        pairs(&[
            ("codesmith", "telchar"),
            ("codesmith", "telchar"),
            ("codesmith.json", "telchar.json"),
            ("codesmith.db", "telchar.db"),
        ])
    );
    h.assert_migrated();
    let s = summary(&r).unwrap().plain();
    assert!(
        s.starts_with("CodeSmith is now Telchar\n\nMoved\n  - "),
        "{s}"
    );
    assert!(
        !s.contains("Not moved"),
        "only the sections that apply: {s}"
    );
    for hand in [
        "CODESMITH_*",
        "`codesmith`",
        "git mv .codesmith .telchar",
        "since 1.0",
    ] {
        assert!(s.contains(hand), "{hand}: {s}");
    }
    // Again: nothing left to do, and nothing is said.
    let again = migrate(&h.plan(), &plain_rename);
    assert!(again.is_empty(), "{again:?}");
    h.assert_migrated();
}

#[test]
fn only_the_new_folders_are_left_alone() {
    let h = Home::new();
    h.write(".config/telchar/telchar.json", "{}");
    h.write(".local/share/telchar/telchar.db", "db");
    let r = migrate(&h.plan(), &plain_rename);
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(h.read(".local/share/telchar/telchar.db"), "db");
}

#[test]
fn when_both_exist_telchars_is_used_and_the_old_one_never_overwrites_it() {
    let h = Home::new();
    h.old_install();
    h.write(".config/telchar/telchar.json", "new");
    h.write(".local/share/telchar/auth.json", "new key");
    let r = migrate(&h.plan(), &plain_rename);
    assert!(r.moved.is_empty() && r.failed.is_empty(), "{r:?}");
    assert_eq!(
        names(&r.both),
        pairs(&[("codesmith", "telchar"), ("codesmith", "telchar")])
    );
    assert_eq!(h.read(".config/telchar/telchar.json"), "new");
    assert_eq!(h.read(".local/share/telchar/auth.json"), "new key");
    assert_eq!(
        h.read(".config/codesmith/codesmith.json"),
        r#"{"model": "test/test-model"}"#
    );
    let s = summary(&r).unwrap().plain();
    assert!(s.contains("is not used"), "{s}");
    // The same every time, and still nothing overwritten.
    assert_eq!(migrate(&h.plan(), &plain_rename), r);
    assert_eq!(h.read(".config/telchar/telchar.json"), "new");
}

#[test]
fn old_file_names_inside_the_new_folders_are_renamed_but_never_over_new_ones() {
    let h = Home::new();
    h.write(".config/telchar/codesmith.json", "old json");
    h.write(".config/telchar/codesmith.jsonc", "old jsonc");
    h.write(".config/telchar/telchar.jsonc", "new jsonc");
    h.write(".local/share/telchar/codesmith.db", "old db");
    h.write(".local/share/telchar/telchar.db", "new db");
    let r = migrate(&h.plan(), &plain_rename);
    assert_eq!(h.read(".config/telchar/telchar.json"), "old json");
    assert_eq!(h.read(".config/telchar/telchar.jsonc"), "new jsonc");
    assert_eq!(h.read(".config/telchar/codesmith.jsonc"), "old jsonc");
    assert_eq!(h.read(".local/share/telchar/telchar.db"), "new db");
    assert_eq!(h.read(".local/share/telchar/codesmith.db"), "old db");
    assert_eq!(
        names(&r.moved),
        pairs(&[("codesmith.json", "telchar.json")])
    );
    assert_eq!(r.both.len(), 2, "{r:?}");
}

#[test]
fn an_interrupted_move_finishes_on_the_next_run() {
    // The config folder moved, the data folder not yet.
    let h = Home::new();
    h.old_install();
    fs::rename(h.p(".config/codesmith"), h.p(".config/telchar")).unwrap();
    migrate(&h.plan(), &plain_rename);
    h.assert_migrated();

    // The data folder moved, and the database's WAL renamed, but not the
    // database: the WAL must end up beside it, nothing lost.
    let h = Home::new();
    h.old_install();
    fs::rename(h.p(".config/codesmith"), h.p(".config/telchar")).unwrap();
    fs::rename(h.p(".local/share/codesmith"), h.p(".local/share/telchar")).unwrap();
    fs::rename(
        h.p(".local/share/telchar/codesmith.db-wal"),
        h.p(".local/share/telchar/telchar.db-wal"),
    )
    .unwrap();
    let r = migrate(&h.plan(), &plain_rename);
    assert!(r.failed.is_empty(), "{r:?}");
    h.assert_migrated();
}

#[cfg(unix)]
#[test]
fn an_interrupted_copy_across_filesystems_is_redone_or_finished() {
    // Half copied: the partial copy is thrown away and the copy redone.
    let h = Home::new();
    h.old_install();
    let partial = h.p(&format!(".local/share/{PARTIAL}telchar-abc123"));
    fs::create_dir_all(partial.join("x")).unwrap();
    fs::write(partial.join("auth.json"), "half").unwrap();
    let r = migrate(&h.plan(), &cross_fs);
    assert!(r.failed.is_empty(), "{r:?}");
    h.assert_migrated();

    // Copied and in place, but the old folder not yet removed: it is
    // removed now, and the copy is what's kept.
    let h = Home::new();
    h.old_install();
    let old = h.p(".local/share/codesmith");
    let new = h.p(".local/share/telchar");
    copy_tree(&old, &new).unwrap();
    fs::write(new.join(MARKER), old.display().to_string()).unwrap();
    let r = migrate(&h.plan(), &cross_fs);
    assert!(r.failed.is_empty() && r.both.is_empty(), "{r:?}");
    h.assert_migrated();

    // A marker naming some other folder is no reason to remove this one.
    let h = Home::new();
    h.old_install();
    h.write(".local/share/telchar/auth.json", "new");
    fs::write(
        h.p(".local/share/telchar").join(MARKER),
        h.p("elsewhere").display().to_string(),
    )
    .unwrap();
    let r = migrate(&h.plan(), &cross_fs);
    assert!(h.has(".local/share/codesmith/auth.json"));
    assert_eq!(r.both.len(), 1, "{r:?}");
}

#[cfg(unix)]
#[test]
fn across_filesystems_folders_are_copied_then_removed_with_links_kept_as_links() {
    use std::os::unix::fs::PermissionsExt;
    let h = Home::new();
    h.old_install();
    let outside = h.p("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret"), "outside").unwrap();
    std::os::unix::fs::symlink(&outside, h.p(".local/share/codesmith/link")).unwrap();
    fs::set_permissions(
        h.p(".local/share/codesmith"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let r = migrate(&h.plan(), &cross_fs);
    assert!(r.failed.is_empty(), "{r:?}");
    h.assert_migrated();
    let link = h.p(".local/share/telchar/link");
    assert!(fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read_link(&link).unwrap(), outside);
    // What the link pointed to wasn't copied, moved or removed.
    assert_eq!(
        fs::read_to_string(outside.join("secret")).unwrap(),
        "outside"
    );
    let mode = fs::metadata(h.p(".local/share/telchar"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[cfg(unix)]
#[test]
fn a_symlinked_old_folder_is_left_alone_and_never_followed() {
    let h = Home::new();
    let dotfiles = h.p("dotfiles/codesmith");
    fs::create_dir_all(&dotfiles).unwrap();
    fs::write(dotfiles.join("codesmith.json"), "mine").unwrap();
    std::os::unix::fs::symlink(&dotfiles, h.p(".config/codesmith")).unwrap();
    let r = migrate(&h.plan(), &plain_rename);
    assert_eq!(r.links, vec![h.p(".config/codesmith")]);
    assert!(r.moved.is_empty(), "{r:?}");
    assert_eq!(
        fs::read_to_string(dotfiles.join("codesmith.json")).unwrap(),
        "mine"
    );
    assert!(!dotfiles.join("telchar.json").exists());
    assert!(!h.has(".config/telchar"));
    assert!(summary(&r).unwrap().plain().contains("is a symlink"));
    // With no Telchar folder, Telchar stops rather than read it in place.
    let e = blocked(&h.plan(), &r).unwrap();
    assert!(
        e.contains("is a symlink") && e.contains("no longer reads it"),
        "{e}"
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_config_file_is_renamed_as_a_link_without_touching_its_target() {
    let h = Home::new();
    h.write("dotfiles/codesmith.json", "mine");
    fs::create_dir_all(h.p(".config/codesmith")).unwrap();
    std::os::unix::fs::symlink(
        h.p("dotfiles/codesmith.json"),
        h.p(".config/codesmith/codesmith.json"),
    )
    .unwrap();
    let r = migrate(&h.plan(), &plain_rename);
    assert!(r.failed.is_empty(), "{r:?}");
    let link = h.p(".config/telchar/telchar.json");
    assert!(fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(h.read(".config/telchar/telchar.json"), "mine");
    assert!(h.has("dotfiles/codesmith.json") && !h.has("dotfiles/telchar.json"));
    // A config file that is a link is not read for mentions either.
    assert!(r.mentions.is_empty(), "{r:?}");
}

#[cfg(unix)]
#[test]
fn a_read_only_folder_fails_clearly_and_moves_on_a_later_run() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return; // root writes anywhere
    }
    let h = Home::new();
    h.old_install();
    let config = h.p(".config");
    fs::set_permissions(&config, fs::Permissions::from_mode(0o555)).unwrap();
    let r = migrate(&h.plan(), &plain_rename);
    fs::set_permissions(&config, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(r.failed.len(), 1, "{r:?}");
    assert!(
        r.failed[0].contains("move it yourself: mv"),
        "{}",
        r.failed[0]
    );
    assert!(h.has(".config/codesmith/codesmith.json") && !h.has(".config/telchar"));
    // The data folder, in a writable place, moved anyway.
    assert!(h.has(".local/share/telchar/telchar.db"));
    assert!(summary(&r).unwrap().plain().contains("Couldn't move"));
    // Once it's writable again, the next run finishes.
    let r = migrate(&h.plan(), &plain_rename);
    assert!(r.failed.is_empty(), "{r:?}");
    h.assert_migrated();
}

#[test]
fn the_home_folders_dot_telchar_is_never_touched() {
    let h = Home::new();
    h.old_install();
    h.write(".telchar/state.json", "another tool's");
    h.write(".telchar/codesmith.json", "theirs");
    h.write(".telchar/codesmith.db", "theirs");
    // Even a plan that names it is refused.
    let plan = Plan {
        config: Some(Place {
            old: h.p(".config/codesmith"),
            new: h.p(".telchar"),
        }),
        config_dir: h.p(".telchar"),
        data: Place {
            old: h.p(".local/share/codesmith"),
            new: h.p(".telchar/data"),
        },
        db: Some(h.p(".telchar/telchar.db")),
        home: Some(h.root.clone()),
    };
    let r = migrate(&plan, &plain_rename);
    assert!(r.moved.is_empty(), "{r:?}");
    assert_eq!(r.failed.len(), 2, "{r:?}");
    assert_eq!(h.read(".telchar/state.json"), "another tool's");
    assert_eq!(h.read(".telchar/codesmith.json"), "theirs");
    assert_eq!(h.read(".telchar/codesmith.db"), "theirs");
    assert!(!h.has(".telchar/data") && !h.has(".telchar/telchar.json"));
    assert!(h.has(".config/codesmith") && h.has(".local/share/codesmith"));
    // The real plan leaves it alone too.
    let r = migrate(&h.plan(), &plain_rename);
    assert!(r.failed.is_empty(), "{r:?}");
    assert_eq!(h.read(".telchar/state.json"), "another tool's");
    assert_eq!(fs::read_dir(h.p(".telchar")).unwrap().count(), 3);
}

/// Bounded stress: processes starting at once (threads with their own
/// lock descriptors, as processes have) move each folder exactly once.
#[test]
fn processes_starting_at_once_move_everything_exactly_once() {
    for round in 0..20 {
        let h = Home::new();
        h.old_install();
        let plan = h.plan();
        let barrier = std::sync::Barrier::new(6);
        let reports: Vec<Report> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..6)
                .map(|i| {
                    let (plan, barrier) = (&plan, &barrier);
                    s.spawn(move || {
                        barrier.wait();
                        #[cfg(unix)]
                        if (i + round) % 2 == 1 {
                            return migrate(plan, &cross_fs);
                        }
                        let _ = (i, round);
                        migrate(plan, &plain_rename)
                    })
                })
                .collect();
            hs.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let moved: usize = reports.iter().map(|r| r.moved.len()).sum();
        assert_eq!(moved, 4, "round {round}: {reports:?}");
        for r in &reports {
            assert!(
                r.failed.is_empty() && r.both.is_empty(),
                "round {round}: {r:?}"
            );
        }
        h.assert_migrated();
    }
}

#[test]
fn a_bridge_database_named_by_telchar_db_is_renamed_beside_it() {
    let h = Home::new();
    h.write("bridge/run/session/codesmith.db", "bridge db");
    h.write("bridge/run/session/codesmith.db-wal", "bridge wal");
    let mut plan = h.plan();
    plan.db = Some(h.p("bridge/run/session/telchar.db"));
    let r = migrate(&plan, &plain_rename);
    assert!(r.failed.is_empty(), "{r:?}");
    assert_eq!(h.read("bridge/run/session/telchar.db"), "bridge db");
    assert_eq!(h.read("bridge/run/session/telchar.db-wal"), "bridge wal");
    // A database of another name is someone's choice: left alone.
    let h = Home::new();
    h.write("elsewhere/codesmith.db", "x");
    let mut plan = h.plan();
    plan.db = Some(h.p("elsewhere/mine.db"));
    assert!(migrate(&plan, &plain_rename).is_empty());
    assert!(h.has("elsewhere/codesmith.db"));
}

#[test]
fn a_custom_config_folder_stays_put_and_only_its_file_is_renamed() {
    let h = Home::new();
    h.write("mine/codesmith.jsonc", "{}");
    h.write(".config/codesmith/codesmith.json", "default");
    let mut plan = h.plan();
    plan.config = None;
    plan.config_dir = h.p("mine");
    let r = migrate(&plan, &plain_rename);
    assert!(r.failed.is_empty(), "{r:?}");
    assert_eq!(h.read("mine/telchar.jsonc"), "{}");
    // The default folder isn't the one in use, so it isn't moved.
    assert!(h.has(".config/codesmith/codesmith.json") && !h.has(".config/telchar"));
}

#[test]
fn config_lines_that_still_say_codesmith_are_pointed_out() {
    let h = Home::new();
    h.write(
        ".config/codesmith/codesmith.jsonc",
        "{\n  \"model\": \"test/test-model\",\n  \"instructions\": [\"~/.config/CodeSmith/rules.md\"]\n}\n",
    );
    let r = migrate(&h.plan(), &plain_rename);
    assert_eq!(r.mentions.len(), 1, "{r:?}");
    assert!(
        r.mentions[0].ends_with("telchar.jsonc line 3"),
        "{:?}",
        r.mentions
    );
    assert!(summary(&r).unwrap().plain().contains("says codesmith"));
}

#[test]
fn paths_in_the_summary_lose_control_characters() {
    let r = Report {
        moved: vec![(
            PathBuf::from("/x/\u{1b}[2Jold\u{202e}"),
            PathBuf::from("/x/new"),
        )],
        ..Report::default()
    };
    let s = summary(&r).unwrap().plain();
    assert!(!s.contains('\u{1b}') && !s.contains('\u{202e}'), "{s:?}");
}

/// Every kind of line a summary can have, with paths outside any home
/// folder so they show as they are.
fn full_report() -> Report {
    Report {
        moved: vec![
            (
                PathBuf::from("/h/.config/codesmith"),
                PathBuf::from("/h/.config/telchar"),
            ),
            (
                PathBuf::from("/h/.local/share/codesmith"),
                PathBuf::from("/h/.local/share/telchar"),
            ),
        ],
        both: vec![(
            PathBuf::from("/h/.local/share/codesmith"),
            PathBuf::from("/h/.local/share/telchar"),
        )],
        links: vec![PathBuf::from("/h/.config/codesmith")],
        stuck: vec![],
        failed: vec!["couldn't rename /h/a to /h/b: denied; rename it yourself".into()],
        mentions: vec!["/h/.config/telchar/telchar.json line 3, 7".into()],
    }
}

#[test]
fn the_summary_reads_in_sections_at_80_columns() {
    let s = summary(&full_report()).unwrap();
    let want = "\
CodeSmith is now Telchar

Moved
  - /h/.config/codesmith → /h/.config/telchar
  - /h/.local/share/codesmith → /h/.local/share/telchar

Not moved
  - /h/.local/share/codesmith is not used: /h/.local/share/telchar is. Remove
    the old one when you no longer need it.
  - /h/.config/codesmith is a symlink, so it wasn't moved, and Telchar doesn't
    read it. Make a telchar link to the same folder and remove this one: Telchar
    renames codesmith.json[c] and codesmith.db in it on its next run.
  - Couldn't rename /h/a to /h/b: denied; rename it yourself

Change by hand
  Telchar no longer reads the old names (since 1.0); it says so where it finds
  one.
  - /h/.config/telchar/telchar.json line 3, 7 says codesmith: check the paths
    there.
  - Shell profiles and scripts that set CODESMITH_* variables: use TELCHAR_*.
  - Scripts, aliases and editor settings that run `codesmith`: use `telchar`
    (there is no codesmith command any more).
  - Config rules and settings that name codesmith (each load names the line).
  - A repository's .codesmith/ folder: git mv .codesmith .telchar

Safe to delete
  They hold nothing you need: delete them when CodeSmith isn't running.
  - ~/.local/state/codesmith
  - ~/.cache/codesmith";
    assert_eq!(s.text(80), want, "\n{}", s.text(80));
}

#[test]
fn the_summary_says_everything_an_upgrader_needs() {
    let s = summary(&full_report()).unwrap().plain();
    for piece in [
        "CodeSmith is now Telchar",
        "/h/.config/codesmith → /h/.config/telchar",
        "/h/.local/share/codesmith is not used: /h/.local/share/telchar is. Remove the old one when you no longer need it.",
        "is a symlink, so it wasn't moved, and Telchar doesn't read it.",
        "Make a telchar link to the same folder and remove this one: Telchar renames codesmith.json[c] and codesmith.db in it on its next run.",
        "Couldn't rename /h/a to /h/b: denied; rename it yourself",
        "telchar.json line 3, 7 says codesmith: check the paths there.",
        "Telchar no longer reads the old names (since 1.0); it says so where it finds one.",
        "CODESMITH_* variables: use TELCHAR_*",
        "run `codesmith`: use `telchar` (there is no codesmith command any more)",
        "Config rules and settings that name codesmith (each load names the line)",
        "git mv .codesmith .telchar",
        "~/.local/state/codesmith",
        "~/.cache/codesmith",
        "hold nothing you need",
        "when CodeSmith isn't running",
    ] {
        assert!(s.contains(piece), "{piece}\n{s}");
    }
}

#[test]
fn only_the_sections_that_apply_are_shown() {
    let titles = |r: &Report| -> Vec<String> {
        summary(r)
            .unwrap()
            .sections
            .into_iter()
            .map(|s| s.title)
            .collect()
    };
    let moved = Report {
        moved: full_report().moved,
        ..Report::default()
    };
    assert_eq!(
        titles(&moved),
        ["Moved", "Change by hand", "Safe to delete"]
    );
    let failed = Report {
        failed: vec!["x failed".into()],
        ..Report::default()
    };
    assert_eq!(
        titles(&failed),
        ["Not moved", "Change by hand", "Safe to delete"]
    );
    let s = summary(&failed).unwrap().plain();
    assert!(s.contains("  - X failed"), "{s}");
    assert!(!s.contains("Moved"), "{s}");
    assert_eq!(
        titles(&full_report()),
        ["Moved", "Not moved", "Change by hand", "Safe to delete"]
    );
}

#[test]
fn summary_lines_fit_any_width_with_hanging_bullets() {
    // A bounded property check: at every width, no line is wider than it
    // (or than the cap), bullets' continuations hang under their text, and
    // nothing is lost: the words come back in order.
    let mut r = full_report();
    r.failed
        .push(format!("/{}/long-unbroken-path", "é".repeat(150)));
    r.failed.push("日本語のフォルダ ".repeat(20));
    let s = summary(&r).unwrap();
    let words = |t: &str| -> String {
        t.split_whitespace()
            .filter(|w| *w != "-")
            .collect::<Vec<_>>()
            .join("")
    };
    let all = words(&s.plain());
    for w in 0..=140 {
        let shown = s.lines(w);
        let cap = w.clamp(20, MAX_WIDTH);
        let mut in_bullet = false;
        for (part, l) in &shown {
            assert!(
                unicode_width::UnicodeWidthStr::width(l.as_str()) <= cap,
                "width {w}: {l:?}"
            );
            assert_eq!(l.trim_end(), l, "no trailing spaces");
            if *part == Part::Detail {
                if l.starts_with("  - ") {
                    in_bullet = true;
                } else if in_bullet {
                    assert!(
                        l.starts_with("    ") && !l.starts_with("     "),
                        "width {w}: {l:?}"
                    );
                }
            } else {
                in_bullet = false;
            }
        }
        let joined: String = shown
            .iter()
            .map(|(_, l)| l.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(words(&joined), all, "width {w}");
        assert_eq!(shown[0].0, Part::Heading);
        assert!(shown[0].1.starts_with("CodeSmith is now"), "{:?}", shown[0]);
        assert_eq!(
            s.text(w),
            shown
                .into_iter()
                .map(|(_, l)| l)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

#[test]
fn a_wide_terminal_still_gets_short_lines() {
    let s = summary(&full_report()).unwrap();
    assert_eq!(s.text(500), s.text(MAX_WIDTH));
    assert!(s.text(500).lines().all(|l| l.chars().count() <= MAX_WIDTH));
    // The record's key doesn't depend on the width.
    assert!(s.plain().lines().any(|l| l.chars().count() > MAX_WIDTH));
}

// ---------------------------------------------------------------------------
// Variables.

fn vars(v: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    v.iter().map(|(k, v)| (k.into(), v.into())).collect()
}

/// D104: old variables are never read, only reported, each with its new
/// name: set to a value or empty, with the new one set (which is used) or
/// not.
#[test]
fn old_variables_are_reported_naming_the_new_ones() {
    let v = vars(&[
        ("CODESMITH_CONFIG", "/a"),
        ("CODESMITH_DB", "/db"),
        ("TELCHAR_DB", "/new"),
        ("CODESMITH_EMPTY", ""),
        ("CODESMITH_BOTH_EMPTY", ""),
        ("TELCHAR_BOTH_EMPTY", ""),
        ("CODESMITH_", "nothing after the prefix"),
        ("codesmith_lower", "not ours"),
        ("XCODESMITH_Y", "not ours"),
        ("PATH", "/bin"),
    ]);
    let got: Vec<(String, String, bool)> = old_vars(&v)
        .into_iter()
        .map(|m| (m.old, m.new, m.new_set))
        .collect();
    let want = [
        ("CODESMITH_BOTH_EMPTY", "TELCHAR_BOTH_EMPTY", true),
        ("CODESMITH_CONFIG", "TELCHAR_CONFIG", false),
        ("CODESMITH_DB", "TELCHAR_DB", true),
        ("CODESMITH_EMPTY", "TELCHAR_EMPTY", false),
    ]
    .map(|(a, b, c)| (a.to_string(), b.to_string(), c));
    assert_eq!(got, want);
    let n = env_notices(&v);
    assert_eq!(
        n,
        [
            "warning: CODESMITH_BOTH_EMPTY is ignored since Telchar 1.0 (TELCHAR_BOTH_EMPTY is set and used): remove it where it is set.",
            "warning: CODESMITH_CONFIG is ignored since Telchar 1.0: rename it TELCHAR_CONFIG where it is set.",
            "warning: CODESMITH_DB is ignored since Telchar 1.0 (TELCHAR_DB is set and used): remove it where it is set.",
            "warning: CODESMITH_EMPTY is ignored since Telchar 1.0: rename it TELCHAR_EMPTY where it is set.",
        ]
    );
    assert!(n.iter().all(|l| !l.contains('\n')), "one line each");
    assert!(env_notices(&vars(&[("TELCHAR_DB", "/x")])).is_empty());
}

#[cfg(unix)]
#[test]
fn a_variable_name_that_isnt_utf8_is_left_alone() {
    use std::os::unix::ffi::OsStringExt;
    let v = vec![(
        OsString::from_vec(b"CODESMITH_\xff".to_vec()),
        OsString::from("x"),
    )];
    assert!(old_vars(&v).is_empty());
}

/// Bounded property: whatever the environment, each old variable is
/// reported once, with the same name under the new prefix, which is
/// marked set exactly when it is; and the notices are one line for each.
#[test]
fn any_environment_maps_each_old_variable_once() {
    let heads = ["CODESMITH_", "TELCHAR_", "OTHER_", "codesmith_", ""];
    let tails = ["A", "DB", "X_Y", "é", "1", ""];
    let mut seed = 11u64;
    for _ in 0..300 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let mut v = Vec::new();
        for j in 0..((seed >> 60) as usize % 8) {
            let r = seed.rotate_left(j as u32 * 7);
            let k = format!(
                "{}{}",
                heads[(r >> 33) as usize % heads.len()],
                tails[(r >> 45) as usize % tails.len()]
            );
            v.push((OsString::from(k), OsString::from("v")));
        }
        let names: Vec<String> = v
            .iter()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        let m = old_vars(&v);
        for e in &m {
            let rest = e.old.strip_prefix("CODESMITH_").unwrap();
            assert!(!rest.is_empty());
            assert_eq!(e.new, format!("TELCHAR_{rest}"));
            assert_eq!(e.new_set, names.contains(&e.new), "{names:?}");
        }
        let n = env_notices(&v);
        assert_eq!(n.len(), m.len());
        for (line, e) in n.iter().zip(&m) {
            assert!(line.contains(&e.old) && line.contains(&e.new), "{line}");
        }
        let olds: BTreeSet<&str> = names
            .iter()
            .filter(|n| n.starts_with("CODESMITH_") && n.len() > "CODESMITH_".len())
            .map(String::as_str)
            .collect();
        let got: BTreeSet<&str> = m.iter().map(|e| e.old.as_str()).collect();
        assert_eq!(got, olds);
        assert_eq!(m.len(), olds.len());
    }
}

// ---------------------------------------------------------------------------
// A repository's folder, and notices.

/// D104: a repository's folder is `.telchar/`, whatever else is there; an
/// old folder is reported once in a process, naming the new one.
#[test]
fn a_repository_folder_is_always_telchars_and_an_old_one_is_reported() {
    hold();
    let d = tempfile::tempdir().unwrap();
    let r = d.path().join("repo-old-folder-test");
    fs::create_dir(&r).unwrap();
    let mine = |n: &Notice| matches!(n, Notice::Text(t) if t.contains("repo-old-folder-test"));
    assert_eq!(project_dir(&r), r.join(".telchar"));
    assert!(!take().iter().any(mine), "nothing to report");
    fs::create_dir(r.join(".codesmith")).unwrap();
    assert_eq!(project_dir(&r), r.join(".telchar"));
    assert_eq!(project_dir(&r), r.join(".telchar"));
    let got: Vec<Notice> = take().into_iter().filter(|n| mine(n)).collect();
    assert_eq!(got.len(), 1, "once: {got:?}");
    let Notice::Text(t) = &got[0] else {
        unreachable!()
    };
    assert!(
        t.contains("no longer reads") && t.contains("git mv .codesmith .telchar"),
        "{t}"
    );
    // Beside a `.telchar/`: still `.telchar/`, with its own advice.
    fs::create_dir(r.join(".telchar")).unwrap();
    assert_eq!(project_dir(&r), r.join(".telchar"));
    let n = project_notice(&r, true);
    assert!(
        n.contains("reads only .telchar/") && n.contains("remove .codesmith/"),
        "{n}"
    );
}

#[test]
fn a_notice_is_recorded_once_in_the_data_folder() {
    let d = tempfile::tempdir().unwrap();
    assert!(first_time(d.path(), "project:/a"));
    assert!(!first_time(d.path(), "project:/a"));
    assert!(first_time(d.path(), "project:/b"));
    assert!(!first_time(d.path(), "project:/b"));
    // An unreadable record shows it again rather than losing it.
    fs::write(d.path().join(SHOWN_FILE), "not json").unwrap();
    assert!(first_time(d.path(), "project:/a"));
    // No data folder yet: shown each time, and nothing is created.
    let missing = d.path().join("missing");
    assert!(first_time(&missing, "x"));
    assert!(first_time(&missing, "x"));
    assert!(!missing.exists());
    // Only the record is left, no temporary files.
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
}

#[test]
fn notices_held_for_the_tui_come_back_in_order() {
    hold();
    let mut r = Report::default();
    r.failed.push("legacy test summary".into());
    let sum = summary(&r).unwrap();
    notice("legacy test one".into());
    notice_summary(sum.clone());
    notice("legacy test two".into());
    let got: Vec<Notice> = take()
        .into_iter()
        .filter(|n| match n {
            Notice::Text(t) => t.starts_with("legacy test"),
            Notice::Summary(s) => s.plain().contains("Legacy test summary"),
        })
        .collect();
    // The summary is kept whole, for the TUI to draw in sections.
    assert_eq!(
        got,
        [
            Notice::Text("legacy test one".into()),
            Notice::Summary(sum),
            Notice::Text("legacy test two".into()),
        ]
    );
}

/// D104: old variables are left in the environment as they are (nothing
/// sets the new names from them), so Telchar and what it starts see only
/// what the user set. In a child copy of this test binary, so the
/// variables are its own.
#[test]
fn old_variables_are_never_copied_to_the_new_names() {
    const NAME: &str = "legacy::tests::old_variables_are_never_copied_to_the_new_names";
    if std::env::var_os("TELCHAR_LEGACY_TEST_CHILD").is_some() {
        let vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        let h = Home::new();
        let _ = run_with(&h.plan(), &plain_rename, &vars);
        let mut seen: Vec<String> = std::env::vars()
            .filter(|(k, _)| k.contains("LTEST"))
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        seen.sort();
        println!("ENV:{}", seen.join(";"));
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
        .env("TELCHAR_LEGACY_TEST_CHILD", "1")
        .env("CODESMITH_LTEST_A", "a")
        .env("CODESMITH_LTEST_B", "old")
        .env("TELCHAR_LTEST_B", "new")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}{err}");
    assert!(
        text.contains("ENV:CODESMITH_LTEST_A=a;CODESMITH_LTEST_B=old;TELCHAR_LTEST_B=new\n"),
        "{text}"
    );
    assert!(
        err.contains("CODESMITH_LTEST_A is ignored since Telchar 1.0: rename it TELCHAR_LTEST_A")
            && err.contains(
                "CODESMITH_LTEST_B is ignored since Telchar 1.0 (TELCHAR_LTEST_B is set and used)"
            ),
        "{err}"
    );
}

// ---------------------------------------------------------------------------
// Review fixes: a failed move, a symlinked folder, the old tool's name.

/// A rename that fails for folders as a busy mount point or a locked
/// folder does.
fn busy(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(from).is_ok_and(|m| m.is_dir()) {
        return Err(io::Error::other("Resource busy"));
    }
    fs::rename(from, to)
}

/// Regression: a data move that failed was followed by the first write
/// making a fresh Telchar folder, after which the old one (with the
/// logins, sessions and remote key) was "not used". 1.0 used it in place;
/// from D104 old folders are never read in place, so Telchar stops with an
/// error naming both folders, every run, and nothing new is made.
#[test]
fn a_failed_move_stops_telchar_and_never_becomes_both() {
    let h = Home::new();
    h.old_install();
    let plan = h.plan();
    for _ in 0..3 {
        let r = migrate(&plan, &busy);
        assert_eq!(r.failed.len(), 2, "{r:?}");
        assert!(r.both.is_empty(), "{r:?}");
        let e = blocked(&plan, &r).unwrap();
        for p in [".local/share/codesmith", ".config/codesmith"] {
            assert!(e.contains(&h.p(p).display().to_string()), "{e}");
        }
        assert!(e.contains("won't start a new, empty folder"), "{e}");
        let e = run_with(&plan, &busy, &[]).unwrap_err();
        assert!(e.contains("couldn't be moved"), "{e}");
        assert!(!h.has(".local/share/telchar") && !h.has(".config/telchar"));
        let s = summary(&r).unwrap().plain();
        assert!(s.contains("move it yourself: mv"), "{s}");
        assert!(!s.contains("is not used"), "{s}");
    }
    // Once the move can be made, it is, whole.
    let r = migrate(&plan, &plain_rename);
    assert!(r.failed.is_empty() && r.both.is_empty(), "{r:?}");
    h.assert_migrated();
    assert_eq!(blocked(&plan, &r), None);
}

/// D104: a config folder that's a symlink (dotfiles) is no longer read
/// through the link: Telchar stops, every run, rather than start without
/// its rules (denies included). Once a Telchar link is made beside it, as
/// the error says, the old file names in it are renamed and the old link
/// is mentioned once.
#[cfg(unix)]
#[test]
fn a_symlinked_config_folder_stops_telchar_until_a_new_link_is_made() {
    let h = Home::new();
    let dotfiles = h.p("dotfiles/codesmith");
    fs::create_dir_all(&dotfiles).unwrap();
    fs::write(dotfiles.join("codesmith.json"), "{}").unwrap();
    std::os::unix::fs::symlink(&dotfiles, h.p(".config/codesmith")).unwrap();
    let plan = h.plan();
    for _ in 0..2 {
        let e = run_with(&plan, &plain_rename, &[]).unwrap_err();
        assert!(e.contains("is a symlink"), "{e}");
        assert!(
            e.contains(&h.p(".config/telchar").display().to_string()),
            "{e}"
        );
    }
    assert!(dotfiles.join("codesmith.json").exists() && !h.has(".config/telchar"));
    std::os::unix::fs::symlink(&dotfiles, h.p(".config/telchar")).unwrap();
    let r = migrate(&plan, &plain_rename);
    assert_eq!(blocked(&plan, &r), None);
    assert!(r.links.is_empty(), "{r:?}");
    assert_eq!(r.both, [(h.p(".config/codesmith"), h.p(".config/telchar"))]);
    assert!(dotfiles.join("telchar.json").exists() && !dotfiles.join("codesmith.json").exists());
    assert!(run_with(&plan, &plain_rename, &[]).is_ok());
}

/// D104: a `TELCHAR_DB` naming the old data folder's database, after the
/// move, is an error naming where it is now, rather than a new, empty
/// database in a new old folder. Before the move, or anywhere else, it's
/// the user's choice.
#[test]
fn a_database_variable_naming_the_moved_folder_is_an_error() {
    let h = Home::new();
    h.old_install();
    let mut plan = h.plan();
    let old_db = h.p(".local/share/codesmith/codesmith.db");
    plan.db = Some(old_db.clone());
    // Before the move: it's there, nothing to say.
    assert_eq!(stale_db(&old_db, &plan), None);
    let e = run_with(&plan, &plain_rename, &[]).unwrap_err();
    assert!(e.contains("TELCHAR_DB names"), "{e}");
    assert!(
        e.contains(&format!(
            "set TELCHAR_DB to {}",
            h.p(".local/share/telchar/telchar.db").display()
        )),
        "{e}"
    );
    assert!(!h.has(".local/share/codesmith"), "not made again");
    assert_eq!(
        stale_db(&h.p(".local/share/codesmith/sub/x.db"), &plan),
        Some(h.p(".local/share/telchar/sub/x.db"))
    );
    // Elsewhere: never.
    assert_eq!(stale_db(&h.p("elsewhere/codesmith.db"), &plan), None);
    plan.db = Some(h.p("elsewhere/telchar.db"));
    assert!(run_with(&plan, &plain_rename, &[]).is_ok());
}

/// The one-time upgrade through [`run_with`]: the summary shows on the
/// first run, and the second run is quiet, with nothing left to move.
#[test]
fn the_summary_shows_once_and_the_next_run_is_quiet() {
    hold();
    let h = Home::new();
    h.old_install();
    let marker = h.p("").display().to_string();
    let mine = |n: &Notice| match n {
        Notice::Summary(s) => s.plain().contains(&marker),
        Notice::Text(t) => t.contains(&marker),
    };
    assert!(run_with(&h.plan(), &plain_rename, &[]).is_ok());
    let first: Vec<Notice> = take().into_iter().filter(|n| mine(n)).collect();
    assert_eq!(first.len(), 1, "{first:?}");
    let Notice::Summary(s) = &first[0] else {
        panic!("{first:?}")
    };
    assert_eq!(s.heading, "CodeSmith is now Telchar");
    h.assert_migrated();
    assert!(run_with(&h.plan(), &plain_rename, &[]).is_ok());
    assert!(!take().iter().any(mine));
    assert!(migrate(&h.plan(), &plain_rename).is_empty());
}

/// D104: rules and settings naming the old tool are found (to be
/// reported), and nothing is changed: no copy under the new name.
#[test]
fn rules_naming_the_old_tool_are_found_and_left_as_they_are() {
    let v = serde_json::json!({
        "plugins": {"codesmith": false},
        "permissions": [
            {"action": "shell", "resource": "rm *", "effect": "deny"},
            {"action": "shell", "resource": "CodeSmith *", "effect": "deny"}
        ]
    });
    let before = v.clone();
    assert!(names_old_tool(&v));
    assert_eq!(v, before);
    for v in [
        serde_json::json!({"plugins": {"codesmith": false}}),
        serde_json::json!({"permissions": [{"action": "codesmith", "resource": "*", "effect": "deny"}]}),
        serde_json::json!({"permissions": [{"action": "read", "resource": "~/.config/codesmith/*", "effect": "allow"}]}),
        serde_json::json!({"agents": {"build": {"permissions": [{"action": "shell", "resource": "codesmith models swap*", "effect": "deny"}]}}}),
        serde_json::json!({"policies": [{"action": "codesmith", "resource": "*", "effect": "deny"}]}),
    ] {
        assert!(names_old_tool(&v), "{v}");
    }
    // Elsewhere in the config, the name means nothing.
    for v in [
        serde_json::json!({"model": "codesmith/m"}),
        serde_json::json!({"plugins": {"telchar": false}}),
        serde_json::json!({"permissions": [{"action": "shell", "resource": "rm *", "effect": "deny", "note": "codesmith"}]}),
    ] {
        assert!(!names_old_tool(&v), "{v}");
    }
}

#[test]
fn the_old_tool_warning_names_the_lines() {
    let text =
        "{\n  \"plugins\": {\"codesmith\": false},\n  \"x\": 1,\n  \"y\": \"CODESMITH *\"\n}";
    assert_eq!(old_name_lines(text), [2, 4]);
    let w = old_tool_warning("/c/telchar.json", &[2, 4]);
    assert!(w.contains("/c/telchar.json line 2, 4"), "{w}");
    assert!(
        w.contains("no longer apply") && w.contains("rename it `telchar`"),
        "{w}"
    );
    assert!(!old_tool_warning("x", &[]).contains("line"));
}

#[test]
fn an_old_daemons_runtime_folders_are_listed() {
    let p = old_runtime_paths();
    assert!(p.iter().any(|x| x.ends_with("/codesmith/shelld")), "{p:?}");
    assert!(p.iter().any(|x| x.ends_with("/codesmith/remote*")), "{p:?}");
    #[cfg(unix)]
    {
        let uid = crate::daemon::fs::euid();
        for kind in ["remote", "bus", "shelld"] {
            let name = format!("/codesmith-{kind}-{uid}");
            assert!(p.iter().any(|x| x.ends_with(&name)), "{name}: {p:?}");
        }
    }
}

/// A CodeSmith daemon still running after the upgrade keeps tokens in its
/// runtime folders: the agent's reads and edits of them ask, and the
/// sandbox protects its state folder's (and, on macOS, all of them).
#[test]
fn an_old_daemons_runtime_folders_are_guarded_and_protected() {
    let guards = crate::permission::secret_guards();
    let (protected, _) = crate::sandbox::protected(&[]);
    for p in old_runtime_paths() {
        for action in ["read", "edit"] {
            assert!(
                guards
                    .iter()
                    .any(|r| r.action == action && r.resource == format!("{p}/*")),
                "{action} {p}"
            );
        }
        let in_state = p.contains("/codesmith/");
        if in_state || cfg!(target_os = "macos") {
            // As written, or with its folder resolved (`/tmp` on macOS).
            let path = Path::new(&p);
            let resolved = path
                .ancestors()
                .find_map(|a| Some((a, a.canonicalize().ok()?)))
                .map(|(a, real)| {
                    let rest = path.strip_prefix(a).unwrap();
                    if rest.as_os_str().is_empty() {
                        real.display().to_string()
                    } else {
                        real.join(rest).display().to_string()
                    }
                });
            assert!(
                protected.contains(&p) || resolved.is_some_and(|r| protected.contains(&r)),
                "{p}: {protected:?}"
            );
        }
    }
}

/// #98: a data folder that keeps a loose mode across the move (a mount
/// point, or a folder made 0755 by hand) is private as soon as it's moved,
/// before anything opens the session store; the files in it keep theirs.
#[cfg(unix)]
#[test]
fn a_moved_data_folder_is_private_at_once() {
    use std::os::unix::fs::PermissionsExt;
    for (rename, how) in [
        (&plain_rename as &Rename, "rename"),
        (&cross_fs as &Rename, "copy"),
    ] {
        let h = Home::new();
        h.old_install();
        let old = h.p(".local/share/codesmith");
        fs::set_permissions(&old, fs::Permissions::from_mode(0o755)).unwrap();
        let notes = old.join("notes.txt");
        fs::write(&notes, "n").unwrap();
        fs::set_permissions(&notes, fs::Permissions::from_mode(0o644)).unwrap();
        let r = migrate(&h.plan(), rename);
        assert!(r.failed.is_empty(), "{how}: {r:?}");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&h.p(".local/share/telchar")), 0o700, "{how}");
        assert_eq!(mode(&h.p(".local/share/telchar/notes.txt")), 0o644, "{how}");
        // The config folder isn't touched by this.
        assert!(h.has(".config/telchar"));
    }
}

/// Nothing moved, nothing changed: an existing Telchar data folder with its
/// own mode is left alone here (the store tightens it when it opens).
#[cfg(unix)]
#[test]
fn a_data_folder_that_didnt_move_keeps_its_mode_here() {
    use std::os::unix::fs::PermissionsExt;
    let h = Home::new();
    let new = h.p(".local/share/telchar");
    fs::create_dir_all(&new).unwrap();
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();
    let r = migrate(&h.plan(), &plain_rename);
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(
        fs::metadata(&new).unwrap().permissions().mode() & 0o777,
        0o755
    );
}
