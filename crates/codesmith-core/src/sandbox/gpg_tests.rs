//! GPG in the sandbox, for a home folder the command line sets
//! (`GNUPGHOME=… git commit -S`, `export GNUPGHOME=…`) as well as the
//! environment's.
//!
//! A field run set `GNUPGHOME=/x/gnupg git -c gpg.program=… -c
//! user.signingkey=… commit -S` inline. The policy only read `GNUPGHOME`
//! from the environment, so that home got nothing: its private keys
//! weren't protected and its `trustdb.gpg` wasn't writable (verifying a
//! signature stops on that). With no agent running, GPG's attempt to
//! start one in the sandbox failed, and came back as a folder to offer,
//! or with nobody to ask as a refused write. The agent then signed with
//! an SSH key instead.
//!
//! The policy tests run everywhere. The tests that run `gpg` make a
//! throwaway home and key in a temp folder (never `~/.gnupg`), and skip
//! where `gpg` isn't installed or the machine can't sandbox.

use super::tests::{allow_all, env_with, git_here, git_ok, sandboxed, supported, GIT};
use super::*;
use crate::permission::{Effect, Rule};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn inputs<'a>(
    project: Option<&'a Path>,
    rules: &'a [Rule],
    env: Option<&'a std::collections::BTreeMap<String, String>>,
    gpg_homes: &'a [PathBuf],
    settings: &'a Settings,
) -> Inputs<'a> {
    Inputs {
        project,
        session_id: "gpg-tests",
        settings,
        grants: &[],
        rules,
        env,
        gpg_homes,
    }
}

/// A folder that looks like a GPG home (a keyring), outside every write
/// folder.
fn fake_home() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let h = d.path().canonicalize().unwrap().join("gnupg");
    std::fs::create_dir(&h).unwrap();
    std::fs::write(h.join("pubring.kbx"), "").unwrap();
    (d, h)
}

fn shown(p: &Path) -> String {
    p.display().to_string()
}

// ---------- the policy ----------

/// Regression: a home the command line sets gets what the default home
/// gets. Before, it got nothing.
#[test]
fn a_home_set_on_the_command_line_gets_what_the_default_home_gets() {
    let (_d, h) = fake_home();
    let s = Settings::default();
    let homes = [h.clone()];
    let p = policy(&inputs(None, &[], None, &homes, &s)).unwrap();
    for f in ["trustdb.gpg", "random_seed"] {
        assert!(p.writes(&h.join(f)), "{f} writable: {:?}", p.write);
    }
    for f in [
        "gpg-agent.conf",
        "gpg.conf",
        "common.conf",
        "pubring.kbx",
        "sshcontrol",
        "trustdb.gpg.lock",
        "S.gpg-agent",
        "x/y",
    ] {
        assert!(!p.writes(&h.join(f)), "{f} not writable: {:?}", p.write);
    }
    assert!(!p.writes(&h), "the folder itself isn't writable");
    for f in [
        "private-keys-v1.d",
        "private-keys-v1.d/ABC.key",
        "secring.gpg",
        "openpgp-revocs.d/X.rev",
    ] {
        let path = h.join(f);
        assert!(p.refuses_read(&path), "{f} protected: {:?}", p.protected);
        assert!(!p.writes(&path), "{f} not writable");
    }
    assert!(
        !p.refuses_read(&h.join("pubring.kbx")),
        "the keyring is readable"
    );
    for s in ["S.gpg-agent", "S.gpg-agent.extra", "S.keyboxd"] {
        assert!(p.sockets.contains(&h.join(s)), "{s}: {:?}", p.sockets);
    }
    assert_eq!(p.gpg_homes.first(), Some(&h));
    // The profile says so too.
    let (text, params) = macos::profile(&p).unwrap();
    assert!(text.contains("(deny file-read* file-write*"), "{text}");
    let trust = shown(&h.join("trustdb.gpg"));
    assert!(params.iter().any(|(_, v)| *v == trust), "{params:?}");
    assert!(!params.iter().any(|(_, v)| *v == shown(&h)), "{params:?}");
}

/// The environment's own home (`GNUPGHOME` in the session's
/// environment) has its private keys protected too, as `~/.gnupg` has.
#[test]
fn the_environments_home_has_its_keys_protected() {
    let (_d, h) = fake_home();
    let env = env_with(&[("GNUPGHOME", &shown(&h))]);
    let s = Settings::default();
    let p = policy(&inputs(None, &[], Some(&env), &[], &s)).unwrap();
    assert!(
        p.refuses_read(&h.join("private-keys-v1.d/K.key")),
        "{:?}",
        p.protected
    );
    assert!(p.writes(&h.join("trustdb.gpg")));
    assert!(p.sockets.contains(&h.join("S.gpg-agent")));
    assert_eq!(p.gpg_homes, vec![h.clone()]);
    // With a home on the command line too, GPG's failures are put on
    // that one; the environment's keeps its protection and files.
    let (_d2, line) = fake_home();
    let homes = [line.clone()];
    let p = policy(&inputs(None, &[], Some(&env), &homes, &s)).unwrap();
    assert_eq!(p.gpg_homes, vec![line.clone()]);
    assert!(p.refuses_read(&h.join("private-keys-v1.d/K.key")));
    assert!(p.refuses_read(&line.join("private-keys-v1.d/K.key")));
    assert!(p.writes(&h.join("trustdb.gpg")) && p.writes(&line.join("trustdb.gpg")));
}

/// Regression: a home inside a folder the command may write anyway (a
/// new one in the project, a test's in `$TMPDIR`), on the command line or
/// in the environment, is the command's own, as before: nothing is added
/// for it. Protecting its private keys there protected nothing (a command
/// can move the folder they're in) and broke GPG: the agent a command
/// started there couldn't read the keys and went on running that way, for
/// `gpg` outside CodeSmith too. On Linux, a protected path in the project
/// also cost the project its single write rule, so a command couldn't
/// make files at its root.
#[test]
fn a_home_inside_a_write_folder_is_the_commands_own() {
    let proj = tempfile::tempdir().unwrap();
    let root = proj.path().canonicalize().unwrap();
    std::fs::write(root.join("Cargo.toml"), "").unwrap();
    let h = root.join("testhome");
    std::fs::create_dir_all(h.join("private-keys-v1.d")).unwrap();
    std::fs::write(h.join("pubring.kbx"), "").unwrap();
    let s = Settings::default();
    let without = policy(&inputs(Some(&root), &[], None, &[], &s)).unwrap();
    let tmp_home = without.tmpdir.join("gh");
    let in_proj = env_with(&[("GNUPGHOME", &shown(&h))]);
    let in_tmp = env_with(&[("GNUPGHOME", &shown(&tmp_home))]);
    let homes = [h.clone()];
    let relative = [root.join("x/../testhome")];
    for (label, inp) in [
        ("inline", inputs(Some(&root), &[], None, &homes, &s)),
        (
            "inline, relative",
            inputs(Some(&root), &[], None, &relative, &s),
        ),
        (
            "environment",
            inputs(Some(&root), &[], Some(&in_proj), &[], &s),
        ),
        (
            "temp folder",
            inputs(Some(&root), &[], Some(&in_tmp), &[], &s),
        ),
    ] {
        assert_eq!(check_gpg_homes(&inp).unwrap(), Ok(()), "{label}");
        let p = policy(&inp).unwrap();
        for w in &p.write {
            assert!(without.write.contains(w), "{label}: {w:?} added");
        }
        assert_eq!(p.protected, without.protected, "{label}");
        if label.starts_with("inline") {
            // A GPG failure isn't put on `~/.gnupg` either.
            assert!(p.gpg_homes.is_empty(), "{label}: {:?}", p.gpg_homes);
        }
        for g in [&h, &tmp_home] {
            assert!(!p.gpg_homes.contains(g), "{label}: {:?}", p.gpg_homes);
            assert!(
                !p.refuses_read(&g.join("private-keys-v1.d/K.key")),
                "{label}"
            );
            assert!(p.writes(&g.join("private-keys-v1.d/K.key")), "{label}");
            assert!(p.writes(&g.join("gpg-agent.conf")), "{label}");
        }
        // Linux's write rules: the project stays one, whole.
        let covered: Vec<PathBuf> = p
            .write
            .iter()
            .flat_map(|w| cover(w, &p.protected, &[]))
            .collect();
        assert!(covered.contains(&root), "{label}: {covered:?}");
        assert!(!covered.contains(&root.join("Cargo.toml")), "{label}");
    }
}

/// A home whose private keys (or revocation certificates) are a symlink
/// to a folder elsewhere: the folder it points to is protected too, as
/// for `~/.gnupg`. Before, only the link's own path was.
#[test]
fn a_homes_linked_key_folder_is_protected_where_it_points() {
    let (_d, h) = fake_home();
    let base = h.parent().unwrap().to_path_buf();
    for name in ["private-keys-v1.d", "openpgp-revocs.d"] {
        let real = base.join(format!("real-{name}"));
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, h.join(name)).unwrap();
    }
    let s = Settings::default();
    let homes = [h.clone()];
    let env = env_with(&[("GNUPGHOME", &shown(&h))]);
    for (label, inp) in [
        ("inline", inputs(None, &[], None, &homes, &s)),
        ("environment", inputs(None, &[], Some(&env), &[], &s)),
    ] {
        let p = policy(&inp).unwrap();
        for name in ["private-keys-v1.d", "openpgp-revocs.d"] {
            let real = base.join(format!("real-{name}"));
            assert!(p.refuses_read(&h.join(name).join("K")), "{label} {name}");
            assert!(
                p.refuses_read(&real.join("K")),
                "{label} {name}: {:?}",
                p.protected
            );
            assert!(!p.writes(&real.join("K")), "{label} {name}");
        }
    }
}

/// `Policy.gpg_homes` defaults when a policy from an older build (a shell
/// daemon still running) leaves it out.
#[test]
fn a_policy_without_gpg_homes_still_parses() {
    let (_d, h) = fake_home();
    let s = Settings::default();
    let homes = [h.clone()];
    let p = policy(&inputs(None, &[], None, &homes, &s)).unwrap();
    let mut v = serde_json::to_value(&p).unwrap();
    v.as_object_mut().unwrap().remove("gpg_homes").unwrap();
    let old: Policy = serde_json::from_value(v).unwrap();
    assert!(old.gpg_homes.is_empty());
    assert_eq!(old.write, p.write);
    assert_eq!(old.protected, p.protected);
}

/// `codesmith debug sandbox` lists the GPG homes.
#[test]
fn describe_lists_the_gpg_homes() {
    let (_d, h) = fake_home();
    let s = Settings::default();
    let homes = [h.clone()];
    let p = policy(&inputs(None, &[], None, &homes, &s)).unwrap();
    let d = describe(&p);
    assert!(d.contains(&format!("GPG homes:\n  {}\n", shown(&h))), "{d}");
}

/// Hostile homes: each is refused with a message saying why and what to
/// do, and the policy built anyway (as every other caller builds it)
/// widens nothing: the same writes and sockets as without it.
#[test]
fn hostile_homes_are_refused_and_widen_nothing() {
    let home = dirs::home_dir().unwrap();
    let (_d, good) = fake_home();
    let base = good.parent().unwrap().to_path_buf();
    // A folder a deny rule protects, and links to it and to the home.
    let secret = base.join("secret");
    std::fs::create_dir(&secret).unwrap();
    std::fs::write(secret.join("pubring.kbx"), "").unwrap();
    let rules = vec![Rule::new("read", &shown(&secret), Effect::Deny)];
    let link_secret = base.join("to-secret");
    let link_home = base.join("to-home");
    let link_root = base.join("to-root");
    std::os::unix::fs::symlink(&secret, &link_secret).unwrap();
    std::os::unix::fs::symlink(&home, &link_home).unwrap();
    std::os::unix::fs::symlink("/", &link_root).unwrap();
    // Not a GPG home.
    let plain = base.join("plain");
    std::fs::create_dir(&plain).unwrap();
    // A home whose trust database is a link to a file elsewhere.
    let linked_trust = base.join("linked-trust");
    std::fs::create_dir(&linked_trust).unwrap();
    std::fs::write(linked_trust.join("pubring.kbx"), "").unwrap();
    let target = base.join("victim");
    std::fs::write(&target, "keep").unwrap();
    std::os::unix::fs::symlink(&target, linked_trust.join("trustdb.gpg")).unwrap();
    let linked_seed = base.join("linked-seed");
    std::fs::create_dir(&linked_seed).unwrap();
    std::fs::write(linked_seed.join("trustdb.gpg"), "").unwrap();
    std::os::unix::fs::symlink(&target, linked_seed.join("random_seed")).unwrap();
    let cases: Vec<(PathBuf, &str)> = vec![
        (PathBuf::from("/"), "home folder or a folder above it"),
        (home.clone(), "home folder or a folder above it"),
        (home.join("x/../"), "home folder or a folder above it"),
        (
            home.parent().unwrap().to_path_buf(),
            "home folder or a folder above it",
        ),
        (link_home.clone(), "home folder or a folder above it"),
        (link_root.clone(), "home folder or a folder above it"),
        (PathBuf::from("/tmp"), "shared folder"),
        (home.join(".ssh"), "protects"),
        (home.join(".ssh/config.d"), "protects"),
        (home.join(".gnupg/private-keys-v1.d"), "protects"),
        (home.join(".aws"), "protects"),
        (secret.clone(), "protects"),
        (secret.join("inner"), "protects"),
        (link_secret.clone(), "protects"),
        (plain.clone(), "isn't a GPG home"),
        (base.join("missing"), "isn't a GPG home"),
        (linked_trust.clone(), "is a symlink"),
        (linked_seed.clone(), "is a symlink"),
    ];
    let s = Settings::default();
    let without = policy(&inputs(None, &rules, None, &[], &s)).unwrap();
    for (h, why) in cases {
        let homes = [h.clone()];
        let inp = inputs(None, &rules, None, &homes, &s);
        let refused = check_gpg_homes(&inp).unwrap();
        let msg = refused.expect_err(&format!("{} refused", h.display()));
        assert!(msg.starts_with("Not run: "), "{msg}");
        assert!(msg.contains(why), "{}: {msg}", h.display());
        assert!(
            msg.contains("GNUPGHOME") || msg.contains("symlink"),
            "{msg}"
        );
        let p = policy(&inp).unwrap();
        assert_eq!(p.write, without.write, "{}", h.display());
        assert_eq!(p.sockets, without.sockets, "{}", h.display());
        assert_eq!(p.gpg_homes, without.gpg_homes, "{}", h.display());
        assert!(!p.writes(&target), "{}", h.display());
        assert!(!p.writes(&home.join("trustdb.gpg")), "{}", h.display());
    }
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
    // The good one beside them is honoured.
    let homes = [good.clone()];
    assert_eq!(
        check_gpg_homes(&inputs(None, &rules, None, &homes, &s)).unwrap(),
        Ok(())
    );
}

/// The environment's home with a linked trust database: the link isn't
/// followed (before, the policy made the file it points to writable).
#[test]
fn the_environments_home_never_makes_a_linked_file_writable() {
    let (_d, h) = fake_home();
    let target = h.parent().unwrap().join("victim");
    std::fs::write(&target, "keep").unwrap();
    std::os::unix::fs::symlink(&target, h.join("trustdb.gpg")).unwrap();
    let env = env_with(&[("GNUPGHOME", &shown(&h))]);
    let s = Settings::default();
    let p = policy(&inputs(None, &[], Some(&env), &[], &s)).unwrap();
    assert!(!p.writes(&target), "{:?}", p.write);
    assert!(p.writes(&h.join("random_seed")));
}

// ---------- reading GPG's failures ----------

#[test]
fn gpgs_failure_to_start_its_agent_is_never_a_folder_to_offer() {
    let (_d, h) = fake_home();
    let s = Settings::default();
    let homes = [h.clone()];
    let p = policy(&inputs(None, &[], None, &homes, &s)).unwrap();
    let cwd = Path::new("/");
    let hs = shown(&h);
    // macOS: the lock file GPG makes before starting the agent.
    let mac = format!(
        "gpg: failed to create temporary file '{hs}/.#lk0x0000000104c6f780.host.40857': Operation not permitted\n\
         gpg: can't connect to the gpg-agent: Operation not permitted\n\
         gpg: keydb_search failed: No agent running\n"
    );
    let agent = Some(Refusal::Gpg(GpgFailure {
        home: h.clone(),
        kind: GpgKind::Agent,
    }));
    assert_eq!(refused_write(&mac, cwd, &p), agent);
    // Linux: Landlock says "Permission denied"; the socket's folder.
    let linux = format!("gpg: error binding socket to '{hs}/S.gpg-agent': Permission denied\n");
    assert_eq!(refused_write(&linux, cwd, &p), agent);
    // GnuPG 2.4 on Linux: the keyring's lock, taken even to sign.
    let lock = format!(
        "gpg: failed to create temporary file '{hs}/.#lk0x0000aaf5c0722090.runner.30358': Permission denied\n\
         gpg: can't allocate lock for '{hs}/pubring.kbx'\n"
    );
    let locked = Some(Refusal::Gpg(GpgFailure {
        home: h.clone(),
        kind: GpgKind::Lock,
    }));
    assert_eq!(refused_write(&lock, cwd, &p), locked);
    let note = gpg_lock_note(&h);
    assert!(
        note.contains("use-keyboxd") && note.contains("lock-never"),
        "{note}"
    );
    assert!(note.contains("Don't sign another way instead"), "{note}");
    // No path at all: the first home.
    for out in [
        "gpg: signing failed: No agent running\nerror: gpg failed to sign the data\n",
        "gpg: can't connect to the gpg-agent: IPC connect call failed\n",
        "gpg: error opening key DB: No Keybox daemon running\n",
        "gpg: can't connect to the keyboxd: IPC connect call failed\n",
    ] {
        assert_eq!(refused_write(out, cwd, &p), agent, "{out}");
    }
    // A protected file in the home is still reported as protected.
    let prot = format!("cat: {hs}/private-keys-v1.d/K.key: Operation not permitted\n");
    assert_eq!(
        refused_write(&prot, cwd, &p),
        Some(Refusal::Protected(h.join("private-keys-v1.d/K.key")))
    );
    // Mentions outside GPG's own lines change nothing.
    assert_eq!(refused_write("echo: No agent running\n", cwd, &p), None);
    let note = gpg_note(&h);
    assert!(
        note.contains(&format!("GNUPGHOME={hs} gpg-connect-agent /bye")),
        "{note}"
    );
    assert!(note.contains("Don't sign another way instead"), "{note}");
}

/// Regression: GPG failing in a home the policy doesn't know (a
/// `GNUPGHOME` only the run knows, set in a script, or a relative one
/// after a `cd`) isn't put on the policy's home (before the first fix,
/// the note named `~/.gnupg`, whose agent has nothing to do with it).
/// The note names the home the refused lock file or socket is in, and
/// the folder is never offered (the maintainer, 2026-11-30: before, it was, as any
/// other folder, and an agent started there could read the keys).
#[test]
fn a_failure_in_a_home_the_policy_doesnt_know_names_that_home() {
    let (_d, h) = fake_home();
    let env = env_with(&[("GNUPGHOME", &shown(&h))]);
    let s = Settings::default();
    let p = policy(&inputs(None, &[], Some(&env), &[], &s)).unwrap();
    assert_eq!(p.gpg_homes, vec![h.clone()]);
    let other = tempfile::tempdir().unwrap();
    let o = other.path().canonicalize().unwrap().join("h");
    std::fs::create_dir(&o).unwrap();
    let os = shown(&o);
    let cwd = Path::new("/");
    let agent = (
        None,
        Some(GpgFailure {
            home: o.clone(),
            kind: GpgKind::Agent,
        }),
    );
    for out in [
        format!(
            "gpg: failed to create temporary file '{os}/.#lk0x0000000104c6f780.host.40857': Operation not permitted\n\
             gpg: can't connect to the gpg-agent: Operation not permitted\n\
             gpg: keydb_search failed: No agent running\n"
        ),
        format!(
            "gpg: error binding socket to '{os}/S.gpg-agent': Permission denied\n\
             gpg: signing failed: No agent running\n"
        ),
        format!("gpg: lock '{os}/gnupg_spawn_agent_sentinel.lock' not made: Permission denied\n"),
        format!("gpg: can't create '{os}/public-keys.d/pubring.db.lock': Permission denied\n"),
    ] {
        assert_eq!(refusals(&out, cwd, &p), agent, "{out}");
        assert!(
            matches!(refused_write(&out, cwd, &p), Some(Refusal::Gpg(ref f)) if f.home == o),
            "{out}"
        );
    }
    // The keyring's lock (GnuPG 2.4 on Linux): the lock note, for that home.
    let lock = format!(
        "gpg: failed to create temporary file '{os}/.#lk0x0000aaf5c0722090.runner.30358': Permission denied\n\
         gpg: can't allocate lock for '{os}/pubring.kbx'\n"
    );
    assert_eq!(
        refusals(&lock, cwd, &p),
        (
            None,
            Some(GpgFailure {
                home: o.clone(),
                kind: GpgKind::Lock,
            })
        )
    );
    // A relative path, from the working folder.
    let rel = "gpg: failed to create temporary file 'h/.#lk0x1f.host.2': Operation not permitted\n";
    assert_eq!(refusals(rel, other.path(), &p), agent);
}

/// Which refused paths are GPG's own files, and the home each names. The
/// home comes from what a command printed, so only GPG's exact names
/// count, never `/` or a folder straight under it.
#[test]
fn the_home_is_derived_from_gpgs_own_file_names_only() {
    let h = Path::new("/x/y/gnupg");
    for name in [
        ".#lk0x0000000104c6f780.host.40857",
        ".#lk0xA.h",
        "pubring.kbx.lock",
        "pubring.gpg.lock",
        "trustdb.gpg.lock",
        "secring.gpg.lock",
        "gnupg_spawn_agent_sentinel.lock",
        "gnupg_spawn_keyboxd_sentinel.lock",
        "S.gpg-agent",
        "S.gpg-agent.ssh",
        "S.keyboxd",
        "public-keys.d/pubring.db.lock",
        "public-keys.d/.#lk0x1.host.2",
    ] {
        let p = h.join(name);
        assert!(is_gpg_file(&p), "{name}");
        assert_eq!(gpg_file_home(&p).as_deref(), Some(h), "{name}");
    }
    for name in [
        ".#lk",
        ".#lk0x",
        ".#lk0x.host",
        ".#lk0x12",
        ".#lk0x12.",
        ".#lk0xZZ.host.1",
        ".#lkfoo",
        ".#notes.txt",
        "pubring.kbx",
        "trustdb.gpg",
        "random_seed",
        "gpg-agent.conf",
        "foo.lock",
        "S.",
        "S.other",
        "S.gpg-agent.x",
        "é.lock",
    ] {
        let p = h.join(name);
        assert!(!is_gpg_file(&p), "{name}");
        assert_eq!(gpg_file_home(&p), None, "{name}");
    }
    // Never `/` or straight under it; never a relative path.
    for p in [
        "/.#lk0x1.h.2",
        "/tmp/.#lk0x1.h.2",
        "/public-keys.d/pubring.db.lock",
        "/tmp/public-keys.d/pubring.db.lock",
        "h/.#lk0x1.h.2",
        ".#lk0x1.h.2",
    ] {
        assert_eq!(gpg_file_home(Path::new(p)), None, "{p}");
    }
    assert_eq!(
        gpg_file_home(Path::new("/tmp/h/S.gpg-agent")).as_deref(),
        Some(Path::new("/tmp/h"))
    );
    // Linux's socket folder says nothing about which home.
    let run = Path::new("/run/user/1000/gnupg/d.abc/S.gpg-agent");
    assert_eq!(
        gpg_file_home(run).is_none(),
        cfg!(target_os = "linux"),
        "{run:?}"
    );
}

/// Bounded property test: a home is only ever derived from GPG's own
/// file names, is always the folder the file is in (or above
/// `public-keys.d`), and is never `/` or a folder straight under it.
#[test]
fn derived_homes_over_random_paths() {
    let mut seed: u64 = 0x6770_6731;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let parts = [
        "",
        "a",
        "tmp",
        "public-keys.d",
        ".#lk0x",
        "1f",
        ".",
        "host",
        "S.",
        "gpg-agent",
        "lock",
        "pubring.kbx",
        "é",
        " ",
        "'",
        "$(x)",
        "..",
    ];
    for _ in 0..2000 {
        let mut p = String::new();
        for _ in 0..1 + next() % 4 {
            p.push('/');
            for _ in 0..1 + next() % 3 {
                p.push_str(parts[(next() % parts.len() as u64) as usize]);
            }
        }
        let path = Path::new(&p);
        let Some(home) = gpg_file_home(path) else {
            continue;
        };
        assert!(is_gpg_file(path), "{p}");
        assert!(path.starts_with(&home), "{p}");
        let under = path.strip_prefix(&home).unwrap();
        assert!(
            under.components().count() == 1
                || under.starts_with("public-keys.d") && under.components().count() == 2,
            "{p}"
        );
        assert!(home.parent().and_then(Path::parent).is_some(), "{p}");
    }
}

/// A home named in a note can come from a command's output: in the
/// command the note gives, it stays one shell word.
#[test]
fn a_home_in_the_note_is_one_shell_word() {
    for (home, word) in [
        ("/tmp/h", "/tmp/h"),
        ("/a b/h", "'/a b/h'"),
        ("/x/$(touch y)/h", "'/x/$(touch y)/h'"),
        ("/x/it's/h", "'/x/it'\\''s/h'"),
        ("/x/;rm/h", "'/x/;rm/h'"),
        ("/x/`id`/h", "'/x/`id`/h'"),
        ("/x/é/h", "'/x/é/h'"),
        ("", "''"),
    ] {
        assert_eq!(shell_word(home), word, "{home}");
        if !home.is_empty() {
            let note = gpg_note(Path::new(home));
            assert!(
                note.contains(&format!("`GNUPGHOME={word} gpg-connect-agent /bye`")),
                "{note}"
            );
        }
    }
    // Through the output: a refused lock file in a folder with a space
    // and a `$(…)` in its name.
    let d = tempfile::tempdir().unwrap();
    let h = d.path().canonicalize().unwrap().join("a b $(touch y)");
    std::fs::create_dir(&h).unwrap();
    let s = Settings::default();
    let p = policy(&inputs(None, &[], None, &[], &s)).unwrap();
    let out = format!(
        "gpg: failed to create temporary file '{}/.#lk0x1.host.2': Operation not permitted\n",
        shown(&h)
    );
    let Some(Refusal::Gpg(f)) = refused_write(&out, Path::new("/"), &p) else {
        panic!("{out}");
    };
    assert_eq!(f.home, h);
    assert!(
        f.note().contains(&format!(
            "`GNUPGHOME={} gpg-connect-agent /bye`",
            shell_word(&shown(&h))
        )),
        "{}",
        f.note()
    );
}

/// A refusal that isn't GPG's, in the same output as GPG's, is the other
/// part of [`refusals`], whichever comes first; [`refused_write`] still
/// puts GPG's first. GPG's lock files are never that other part.
#[test]
fn another_refusal_beside_gpgs_is_kept() {
    let (_d, h) = fake_home();
    let s = Settings::default();
    let p = policy(&inputs(None, &[], None, &[], &s)).unwrap();
    let hs = shown(&h);
    let other = tempfile::tempdir().unwrap();
    let o = other.path().canonicalize().unwrap();
    let os = shown(&o);
    let cwd = Path::new("/");
    let gpg_line = format!(
        "gpg: failed to create temporary file '{hs}/.#lk0x1.host.2': Operation not permitted"
    );
    let other_line = format!("sh: {os}/f: Operation not permitted");
    let gpg = Some(GpgFailure {
        home: h.clone(),
        kind: GpgKind::Agent,
    });
    let write = Some(Refusal::Write {
        path: o.join("f"),
        folder: o.clone(),
    });
    for out in [
        format!("{gpg_line}\n{other_line}\n"),
        format!("{other_line}\n{gpg_line}\n"),
    ] {
        assert_eq!(
            refusals(&out, cwd, &p),
            (write.clone(), gpg.clone()),
            "{out}"
        );
        assert_eq!(
            refused_write(&out, cwd, &p),
            Some(Refusal::Gpg(gpg.clone().unwrap())),
            "{out}"
        );
    }
    // Only the other: main's handling, unchanged.
    assert_eq!(
        refusals(&format!("{other_line}\n"), cwd, &p),
        (write.clone(), None)
    );
    // A protected path beside GPG's: both.
    let prot = "cat: ~/.ssh/id_x: Operation not permitted"
        .replace('~', &shown(&canonical(&dirs::home_dir().unwrap())));
    let (first, g) = refusals(&format!("{prot}\n{gpg_line}\n"), cwd, &p);
    assert!(matches!(first, Some(Refusal::Protected(_))), "{first:?}");
    assert_eq!(g, gpg);
}

/// Regression: a refused write in a GPG home that isn't GPG starting its
/// agent (editing `gpg-agent.conf` or `gpg.conf`, importing into a
/// keyring) says the GPG folder isn't writable from the sandbox. Before,
/// it said GPG couldn't reach its agent.
#[test]
fn a_plain_write_in_a_gpg_home_is_explained_as_one() {
    let (_d, h) = fake_home();
    let s = Settings::default();
    let homes = [h.clone()];
    let p = policy(&inputs(None, &[], None, &homes, &s)).unwrap();
    let hs = shown(&h);
    let cwd = Path::new("/");
    for (out, file) in [
        (
            format!("sh: {hs}/gpg-agent.conf: Operation not permitted\n"),
            "gpg-agent.conf",
        ),
        (
            format!("sed: couldn't open temporary file {hs}/sedX1b2: Operation not permitted\n"),
            "sedX1b2",
        ),
        (
            format!(
                "tee: {hs}/common.conf: Permission denied\ngpg: signing failed: No agent running\n"
            ),
            "common.conf",
        ),
        (
            format!("gpg: keyblock resource '{hs}/pubring.kbx': Permission denied\n"),
            "pubring.kbx",
        ),
    ] {
        let Some(Refusal::Gpg(f)) = refused_write(&out, cwd, &p) else {
            panic!("{out}: {:?}", refused_write(&out, cwd, &p));
        };
        let note = f.note();
        assert!(!note.contains("couldn't reach its agent"), "{out}: {note}");
        assert!(note.contains(&format!("{hs}/{file}")), "{note}");
        assert!(
            note.contains("only lets a command write trustdb.gpg and random_seed"),
            "{note}"
        );
    }
    // Writes GPG's own files may make stay as they were.
    let ok = format!(
        "gpg: failed to create temporary file '{hs}/.#lk0x1.host.2': Operation not permitted\n"
    );
    assert!(matches!(
        refused_write(&ok, cwd, &p),
        Some(Refusal::Gpg(GpgFailure {
            kind: GpgKind::Agent,
            ..
        }))
    ));
}

/// Bounded property test over random failure outputs: a GPG failure is
/// put on the home of the first GPG path refused (a policy home, or the
/// folder GPG's own lock file or socket is in), or with no path on the
/// first policy home; a refused write in a home is the agent (or lock)
/// for GPG's own lock files and sockets and the folder note for anything
/// else; a protected key is never a GPG note; and nothing GPG's is ever
/// the folder to offer.
#[test]
fn failures_are_put_on_the_right_home_over_random_outputs() {
    let (_d, a) = fake_home();
    let (_d2, b) = fake_home();
    let other = tempfile::tempdir().unwrap();
    let o = other.path().canonicalize().unwrap();
    let s = Settings::default();
    let homes = [a.clone(), b.clone()];
    let p = policy(&inputs(None, &[], None, &homes, &s)).unwrap();
    assert_eq!(p.gpg_homes, vec![a.clone(), b.clone()]);
    let mut seed: u64 = 0x6e70_6768;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let dirs = [&a, &b, &o];
    let names = [
        ".#lk0x01.host.2",
        "S.gpg-agent",
        "S.keyboxd",
        "gpg-agent.conf",
        "gpg.conf",
        "pubring.kbx",
        "private-keys-v1.d/K.key",
        "é.x",
    ];
    let lines: [&dyn Fn(&str) -> String; 5] = [
        &|p| format!("gpg: failed to create temporary file '{p}': Operation not permitted"),
        &|p| format!("gpg: error binding socket to '{p}': Permission denied"),
        &|p| format!("sh: {p}: Operation not permitted"),
        &|p| format!("cat: {p}: Read-only file system"),
        &|p| format!("echo {p}"),
    ];
    let said = [
        "gpg: signing failed: No agent running",
        "gpg: can't connect to the gpg-agent: IPC connect call failed",
        "gpg: can't allocate lock for 'x'",
        "error: gpg failed to sign the data",
        "",
    ];
    for _ in 0..600 {
        let mut out = String::new();
        // (dir index, name index, refused) of each path line.
        let mut seen: Vec<(usize, usize, bool)> = Vec::new();
        for _ in 0..1 + next() % 4 {
            if next() % 3 == 0 {
                out.push_str(said[(next() % said.len() as u64) as usize]);
            } else {
                let d = (next() % dirs.len() as u64) as usize;
                let n = (next() % names.len() as u64) as usize;
                let l = (next() % lines.len() as u64) as usize;
                out.push_str(&lines[l](&shown(&dirs[d].join(names[n]))));
                seen.push((d, n, l != 4));
            }
            out.push('\n');
        }
        let (other_r, gpg) = refusals(&out, Path::new("/"), &p);
        let r = refused_write(&out, Path::new("/"), &p);
        let own = |n: usize| n < 3;
        // The first refused path that is GPG's: anything but a key in a
        // policy home, or GPG's own file elsewhere.
        let first_gpg = seen
            .iter()
            .find(|(d, n, r)| *r && ((*d < 2 && *n != 6) || (*d == 2 && own(*n))));
        match &gpg {
            Some(f) => {
                assert_eq!(r, Some(Refusal::Gpg(f.clone())), "{out}");
                if let Some((d, n, _)) = first_gpg {
                    assert_eq!(&f.home, dirs[*d], "{out}");
                    match &f.kind {
                        GpgKind::Write(path) => {
                            assert!(!own(*n) && *d < 2, "{out}");
                            assert_eq!(path, &dirs[*d].join(names[*n]), "{out}");
                        }
                        _ => assert!(own(*n), "{out}"),
                    }
                } else {
                    // No path: the first policy home.
                    assert_eq!(f.home, a, "{out}");
                }
            }
            None => assert!(first_gpg.is_none(), "{out}"),
        }
        match &other_r {
            Some(Refusal::Protected(path)) => {
                assert!(path.ends_with("private-keys-v1.d/K.key"), "{out}");
            }
            Some(Refusal::Write { path, folder }) => {
                // Never GPG's: not in a policy home, not its own file.
                assert!(!path.starts_with(&a) && !path.starts_with(&b), "{out}");
                assert!(!is_gpg_file(path), "{out}");
                assert!(path.starts_with(folder), "{out}");
            }
            Some(Refusal::Gpg(_)) => panic!("{out}"),
            None => {}
        }
        if gpg.is_none() {
            assert_eq!(r, other_r, "{out}");
        }
    }
}

// ---------- through the shell tool, with a real gpg ----------

/// A throwaway GPG home with a key, made outside the sandbox (which
/// leaves its agent running), in a short folder: a Unix socket's path
/// has a length limit.
struct Home {
    _dir: Option<tempfile::TempDir>,
    home: PathBuf,
    fpr: String,
    gpg: String,
}

impl Home {
    /// On Linux, with `lock-never` in its `gpg.conf`: GnuPG 2.4 there
    /// locks the keyring even to sign, which the sandbox refuses (see
    /// [`a_keyring_lock_failure_is_explained`]).
    fn new() -> Option<Home> {
        Home::made(cfg!(target_os = "linux"))
    }

    fn made(lock_never: bool) -> Option<Home> {
        Home::made_in(None, lock_never)
    }

    /// In folder `parent` (`h` there) when given, else in a new short
    /// temp folder.
    fn made_in(parent: Option<&Path>, lock_never: bool) -> Option<Home> {
        let gpg = crate::shell_select::executable("gpg")?;
        crate::shell_select::executable("gpgconf")?;
        let (dir, home) = match parent {
            Some(p) => (None, p.join("h")),
            None => {
                let dir = tempfile::Builder::new()
                    .prefix("sbg")
                    .tempdir_in("/tmp")
                    .ok()?;
                let home = dir.path().canonicalize().ok()?.join("h");
                (Some(dir), home)
            }
        };
        std::fs::create_dir(&home).ok()?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).ok()?;
        if lock_never {
            std::fs::write(home.join("gpg.conf"), "lock-never\n").ok()?;
        }
        let mut h = Home {
            _dir: dir,
            home,
            fpr: String::new(),
            gpg,
        };
        let made = h
            .run(
                &h.gpg,
                &[
                    "--batch",
                    "--pinentry-mode",
                    "loopback",
                    "--passphrase",
                    "",
                    "--quick-gen-key",
                    "Sandbox Test <t@example.invalid>",
                    "ed25519",
                    "sign",
                    "never",
                ],
            )
            .is_some();
        if !made {
            eprintln!("skipped: gpg couldn't make a throwaway key");
            return None;
        }
        let list = h.run(&h.gpg, &["--batch", "--with-colons", "--list-secret-keys"])?;
        let fpr = list
            .lines()
            .find(|l| l.starts_with("fpr:"))
            .and_then(|l| l.split(':').nth(9))?
            .to_string();
        h.fpr = fpr;
        Some(h)
    }

    /// Run `program args` outside the sandbox with this home; its output
    /// when it succeeds.
    fn run(&self, program: &str, args: &[&str]) -> Option<String> {
        let o = std::process::Command::new(program)
            .args(args)
            .env("GNUPGHOME", &self.home)
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
    }

    fn agent_running(&self) -> bool {
        // Without `--no-autostart` it would start one.
        std::process::Command::new("gpg-connect-agent")
            .args(["--no-autostart", "GETINFO pid", "/bye"])
            .env("GNUPGHOME", &self.home)
            .stdin(std::process::Stdio::null())
            .output()
            .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("D "))
    }

    /// Stop its agent (and keyboxd), and wait until it's gone.
    fn stop(&self) {
        let _ = self.run("gpgconf", &["--kill", "all"]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while self.agent_running() {
            assert!(
                std::time::Instant::now() < deadline,
                "the agent didn't stop"
            );
            std::thread::yield_now();
        }
    }

    /// Start its agent outside the sandbox.
    fn start(&self) {
        let _ = self.run("gpg-connect-agent", &["/bye"]);
        assert!(self.agent_running(), "the agent started");
    }

    /// A command signing a line with this home's key, set inline.
    fn sign(&self, how: &str) -> String {
        let (h, gpg, fpr) = (shown(&self.home), &self.gpg, &self.fpr);
        let args = format!("--batch --pinentry-mode loopback --passphrase '' -u {fpr} --clearsign");
        let run = match how {
            "export" => format!("export GNUPGHOME='{h}'; printf hi | {gpg} {args}"),
            "env" => format!("printf hi | env GNUPGHOME=\"{h}\" {gpg} {args}"),
            _ => format!("printf hi | GNUPGHOME='{h}' {gpg} {args}"),
        };
        format!("{run} >/dev/null && echo SIGNED")
    }

    fn entries(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.home)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with("S."))
            .collect();
        v.sort();
        v
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = self.run("gpgconf", &["--kill", "all"]);
    }
}

/// A home set on the command line reaches its running agent, in every
/// way of setting it, with `network: "none"` too. (This held before the
/// fix: both platforms let a command connect to any local Unix socket.
/// It guards against narrowing that without the homes.)
#[tokio::test(flavor = "multi_thread")]
async fn an_inline_home_signs_through_its_running_agent() {
    let Some(g) = Home::new() else { return };
    let (env, rec) = allow_all();
    let ctx = env.ctx();
    ctx.jobs.clone().unwrap().set_sandbox(Some(Settings {
        network: Some(Network::None),
        ..Default::default()
    }));
    g.start();
    for how in ["inline", "export", "env"] {
        if let Some(o) = sandboxed(&ctx, &g.sign(how)).await {
            assert!(o.contains("SIGNED"), "{how}: {o}");
        }
    }
    assert!(rec.actions().is_empty(), "{:?}", rec.actions());
}

/// Regression: the private keys of a home set on the command line are
/// protected, as `~/.gnupg`'s are (before, a command could read them).
#[tokio::test(flavor = "multi_thread")]
async fn an_inline_homes_private_keys_are_protected() {
    let Some(g) = Home::new() else { return };
    let (env, _) = allow_all();
    let ctx = env.ctx();
    let h = shown(&g.home);
    let keys = g.home.join("private-keys-v1.d");
    assert!(
        std::fs::read_dir(&keys).unwrap().next().is_some(),
        "a key file is there"
    );
    for cmd in [
        format!("GNUPGHOME='{h}' cat '{h}'/private-keys-v1.d/* && echo READ"),
        format!("export GNUPGHOME='{h}'; ls \"$GNUPGHOME/private-keys-v1.d\" && echo READ"),
        format!("GNUPGHOME='{h}' cp -r '{h}/openpgp-revocs.d' . && echo READ"),
    ] {
        if let Some(o) = sandboxed(&ctx, &cmd).await {
            assert!(!o.contains("READ"), "{cmd}: {o}");
            assert!(!o.contains("Key:") && !o.contains("(private-key"), "{o}");
        }
    }
}

/// Regression, the field report: no agent running. The sandbox doesn't
/// let the command start one (it couldn't read the keys, and would keep
/// running that way), doesn't offer the home as a folder to write, and
/// says what to do instead. Nothing is left in the home.
#[tokio::test(flavor = "multi_thread")]
async fn with_no_agent_running_the_output_says_to_start_one() {
    let Some(g) = Home::new() else { return };
    let (env, rec) = allow_all();
    let ctx = env.ctx();
    g.stop();
    let before = g.entries();
    if let Some(o) = sandboxed(&ctx, &g.sign("inline")).await {
        assert!(!o.contains("SIGNED"), "{o}");
        let note = gpg_note(&g.home);
        assert!(o.contains(&note), "{o}");
        assert!(!o.contains("The sandbox refused a write"), "{o}");
        assert!(
            rec.actions().is_empty(),
            "nothing offered: {:?}",
            rec.actions()
        );
        assert!(!g.agent_running(), "no agent was started in the sandbox");
        assert_eq!(g.entries(), before, "nothing written in the home");
    }
}

/// A keyring GnuPG locks even to sign (2.4 on Linux): the output says
/// why the sandbox refuses the lock and what to do, and offers nothing.
/// Where GnuPG doesn't lock to sign (macOS's 2.5), it signs.
#[tokio::test(flavor = "multi_thread")]
async fn a_keyring_lock_failure_is_explained() {
    let Some(g) = Home::made(false) else { return };
    let (env, rec) = allow_all();
    let ctx = env.ctx();
    g.start();
    let before = g.entries();
    if let Some(o) = sandboxed(&ctx, &g.sign("inline")).await {
        if o.contains("can't allocate lock") {
            assert!(o.contains(&gpg_lock_note(&g.home)), "{o}");
            assert!(!o.contains("The sandbox refused a write"), "{o}");
        } else {
            assert!(o.contains("SIGNED"), "{o}");
        }
        assert!(
            rec.actions().is_empty(),
            "nothing offered: {:?}",
            rec.actions()
        );
        assert_eq!(g.entries(), before, "nothing written in the home");
    }
}

/// Regression, the field report's command shape: `GNUPGHOME=… git -c
/// gpg.program=… -c user.signingkey=… commit -S -s` signs with that key,
/// and the signature verifies. Before, verifying failed (`%G?` was `N`):
/// GPG stops with "Fatal: can't open '…/trustdb.gpg': Operation not
/// permitted" when it can't open the trust database for writing.
#[tokio::test(flavor = "multi_thread")]
async fn git_commit_signs_with_an_inline_home() {
    if !git_ok() {
        return;
    }
    let Some(g) = Home::new() else { return };
    let (env, _) = allow_all();
    let ctx = env.ctx();
    git_here(&env.root(), "init -q");
    g.start();
    let (h, gpg, fpr) = (shown(&g.home), &g.gpg, &g.fpr);
    let cmd = format!(
        "GNUPGHOME='{h}' {GIT} -c gpg.program={gpg} -c user.signingkey={fpr} commit -q --allow-empty -S -s -m signed \
         && GNUPGHOME='{h}' {GIT} -c gpg.program={gpg} log -1 --format=sig:%G?:%GF"
    );
    if let Some(o) = sandboxed(&ctx, &cmd).await {
        assert!(o.contains(&format!("sig:G:{fpr}")), "{o}");
    }
}

/// Hostile homes on the command line are refused before anything runs,
/// with the reason; nothing is written.
#[tokio::test(flavor = "multi_thread")]
async fn hostile_inline_homes_are_refused_before_running() {
    let (env, _) = allow_all();
    let ctx = env.ctx();
    let marker = env.root().join("ran");
    // Enough `..` from the project to reach `/`.
    let up = vec![".."; env.root().components().count() + 1].join("/");
    for (home, why) in [
        ("~", "home folder"),
        ("$HOME", "home folder"),
        ("/", "home folder"),
        (up.as_str(), "home folder"),
        ("~/.ssh", "protects"),
        ("\"$HOME/.gnupg/private-keys-v1.d\"", "protects"),
        ("/tmp", "shared folder"),
    ] {
        // `true`, not `gpg`: if the refusal ever went, nothing would run
        // with the real home folder as GPG's.
        let cmd = format!("touch ran; GNUPGHOME={home} true");
        if let Some(o) = sandboxed(&ctx, &cmd).await {
            assert!(o.starts_with("Not run: GNUPGHOME="), "{home}: {o}");
            assert!(o.contains(why), "{home}: {o}");
            assert!(!marker.exists(), "{home}: nothing ran");
        }
    }
}

/// Regression: a home in the project, with no agent running, works as in
/// any folder the command may write: on macOS the command starts the
/// agent there and signs. Whatever happened in the sandbox, `gpg` outside
/// it still signs afterwards. Before, the home's keys were protected, so
/// the agent started in the sandbox couldn't read them ("No secret key")
/// and went on running that way, and `gpg` outside CodeSmith failed too.
#[tokio::test(flavor = "multi_thread")]
async fn a_home_in_the_project_signs_and_leaves_gpg_working() {
    let (env, _) = allow_all();
    let ctx = env.ctx();
    let root = canonical(&env.root());
    let Some(g) = Home::made_in(Some(&root), cfg!(target_os = "linux")) else {
        return;
    };
    g.stop();
    let Some(o) = sandboxed(&ctx, &g.sign("inline")).await else {
        return;
    };
    if cfg!(target_os = "macos") {
        assert!(o.contains("SIGNED"), "{o}");
    }
    assert!(!o.contains("No secret key"), "{o}");
    let args = [
        "--batch",
        "--pinentry-mode",
        "loopback",
        "--passphrase",
        "",
        "-u",
        &g.fpr,
        "--clearsign",
    ];
    assert!(g.run(&g.gpg, &args).is_some(), "gpg still signs outside");
}

/// A new key made in a home in the project (`GNUPGHOME=./kh gpg
/// --quick-gen-key`), as a test's setup does: made, as before. (Before
/// this was fixed, the protected `private-keys-v1.d` stopped the agent
/// from writing it: "agent_genkey failed".) macOS only: on Linux, GPG
/// puts the agent's socket for a home other than `~/.gnupg` in
/// `/run/user/<uid>/gnupg`, which a command can't write.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_key_can_be_made_in_a_home_in_the_project() {
    if !cfg!(target_os = "macos") || crate::shell_select::executable("gpg").is_none() {
        return;
    }
    let (env, _) = allow_all();
    let ctx = env.ctx();
    let root = canonical(&env.root());
    let kh = root.join("kh");
    let cmd = "mkdir -m 700 kh && GNUPGHOME=./kh gpg --batch --pinentry-mode loopback \
               --passphrase '' --quick-gen-key 'R <r@example.invalid>' ed25519 sign never \
               && echo MADE";
    let o = sandboxed(&ctx, cmd).await;
    let _ = std::process::Command::new("gpgconf")
        .args(["--kill", "all"])
        .env("GNUPGHOME", &kh)
        .output();
    if let Some(o) = o {
        assert!(o.contains("MADE"), "{o}");
    }
}

/// Regression: a `GNUPGHOME` only the run knows (`$(cat hp)`), with no
/// agent running. The output names that home, from the path GPG was
/// refused, never the environment's (before, the note said to start the
/// agent for `~/.gnupg`, which doesn't help), and offers nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_home_only_the_run_knows_isnt_mistaken_for_the_environments() {
    // No `lock-never`, so GnuPG's dotlocks name the home on Linux too.
    let Some(g) = Home::made(false) else { return };
    let (env, rec) = allow_all();
    let ctx = env.ctx();
    g.stop();
    std::fs::write(env.root().join("hp"), shown(&g.home)).unwrap();
    let cmd = format!(
        "printf hi | GNUPGHOME=\"$(cat hp)\" {} --batch --pinentry-mode loopback --passphrase '' \
         -u {} --clearsign >/dev/null && echo SIGNED",
        g.gpg, g.fpr
    );
    if let Some(o) = sandboxed(&ctx, &cmd).await {
        assert!(!o.contains("SIGNED"), "{o}");
        if let Some(d) = gnupg_home(None) {
            assert!(!has_gpg_note(&o, &canonical(&d)), "{o}");
        }
        assert!(has_gpg_note(&o, &g.home), "{o}");
        assert!(!o.contains("The sandbox refused a write"), "{o}");
        assert!(rec.actions().is_empty(), "{:?}", rec.requests());
    }
}

/// A command template's `` !`cmd` `` gets the same: a home it sets is
/// given to GPG, a hostile one refuses it with the reason, and GPG
/// failing to reach its agent gets the note.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_templates_home_is_honoured_or_refused() {
    use crate::tool::shell::{prepare_template, template_refusal};
    let (env, _) = allow_all();
    let ctx = env.ctx();
    let root = canonical(&env.root());
    let (_d, h) = fake_home();
    let cmd = format!("GNUPGHOME={} gpg -k", shown(&h));
    match prepare_template(&ctx, &cmd, &root) {
        Ok(t) => {
            let p = t.policy().expect("sandboxed");
            assert!(p.writes(&h.join("trustdb.gpg")), "{:?}", p.write);
            assert!(p.refuses_read(&h.join("private-keys-v1.d/K")));
            assert_eq!(p.gpg_homes.first(), Some(&h));
            let out = "gpg: signing failed: No agent running\n";
            let note = template_refusal(&t, out, &root).unwrap();
            assert_eq!(note, format!("({})", gpg_note(&h)));
        }
        Err(e) => assert!(!supported(), "{e}"),
    }
    let Err(e) = prepare_template(&ctx, "GNUPGHOME=/ gpg -k", &root) else {
        panic!("a hostile home is refused");
    };
    if supported() {
        assert!(
            e.starts_with("Not run: GNUPGHOME=/ is your home folder"),
            "{e}"
        );
    }
}

/// A line that also sets a home only the run knows never has a GPG
/// failure with no path put on the environment's home.
#[tokio::test(flavor = "multi_thread")]
async fn a_line_with_a_home_only_the_run_knows_keeps_the_environments_out() {
    use crate::tool::shell::{prepare_template, template_refusal};
    let (env, _) = allow_all();
    let ctx = env.ctx();
    let root = canonical(&env.root());
    let (_d, h) = fake_home();
    let out = "gpg: signing failed: No agent running\n";
    let Ok(t) = prepare_template(&ctx, "GNUPGHOME=\"$(cat hp)\" gpg -k", &root) else {
        assert!(!supported());
        return;
    };
    assert!(t.policy().unwrap().gpg_homes.is_empty());
    assert_eq!(template_refusal(&t, out, &root), None);
    // With a known home too, that one is named.
    let cmd = format!("GNUPGHOME={} gpg -k; GNUPGHOME=$X gpg -k", shown(&h));
    let t = prepare_template(&ctx, &cmd, &root).unwrap();
    assert_eq!(t.policy().unwrap().gpg_homes, vec![h.clone()]);
    assert_eq!(
        template_refusal(&t, out, &root),
        Some(format!("({})", gpg_note(&h)))
    );
}

/// The two ways a refused folder can be answered: nobody to ask, or no
/// (`external_directory` declined), and yes (it's allowed, and the
/// command runs again).
fn both_answers() -> [(
    crate::tool::testing::Env,
    Arc<crate::tool::testing::Recorder>,
    bool,
); 2] {
    let (no, rec_no) = allow_all();
    let (yes, rec_yes) =
        crate::tool::testing::Env::recording(vec![Rule::new("*", "*", Effect::Allow)]);
    [(no, rec_no, false), (yes, rec_yes, true)]
}

/// A script in the project that signs with `g`'s key, its `GNUPGHOME`
/// set inside it (the shell tool's scan can't see into a script), after
/// running `before`.
fn signing_script(root: &Path, g: &Home, before: &str) {
    let (h, gpg, fpr) = (shown(&g.home), &g.gpg, &g.fpr);
    std::fs::write(
        root.join("sign.sh"),
        format!(
            "{before}\nexport GNUPGHOME='{h}'\nprintf hi | {gpg} --batch --pinentry-mode loopback \
             --passphrase '' -u {fpr} --clearsign >/dev/null\n"
        ),
    )
    .unwrap();
}

/// Whether `o` has the GPG note (the agent's, or the keyring lock's) for
/// home `h`.
fn has_gpg_note(o: &str, h: &Path) -> bool {
    o.contains(&gpg_note(h)) || o.contains(&gpg_lock_note(h))
}

/// Regression (the maintainer, 2026-11-30): a `GNUPGHOME` set only inside a script,
/// no agent running. The output names the home, from the path of the
/// lock file GPG was refused, with the GPG note (start the agent outside
/// CodeSmith, don't sign another way), and the folder is never offered
/// for writing, whoever would answer: an agent started in a writable
/// home whose keys aren't protected could read them. Before, the lock
/// file's folder was offered (with a yes, the agent started in the
/// sandbox and signed with the keys it read).
#[tokio::test(flavor = "multi_thread")]
async fn a_home_set_in_a_script_gets_the_gpg_note_and_is_never_offered() {
    // No `lock-never`: GnuPG takes its dotlocks in the home, so the
    // refused path names it on Linux too.
    let Some(g) = Home::made(false) else { return };
    for (env, rec, yes) in both_answers() {
        let ctx = env.ctx();
        g.stop();
        let before = g.entries();
        signing_script(&env.root(), &g, "true");
        let Some(o) = sandboxed(&ctx, "sh sign.sh && echo SIGNED").await else {
            return;
        };
        assert!(!o.contains("SIGNED"), "yes={yes}: {o}");
        assert!(has_gpg_note(&o, &g.home), "yes={yes}: {o}");
        assert!(o.contains("Don't sign another way instead"), "{o}");
        assert!(!o.contains("The sandbox refused a write"), "yes={yes}: {o}");
        assert!(
            rec.actions().is_empty(),
            "yes={yes}: nothing offered: {:?}",
            rec.requests()
        );
        if let Some(d) = gnupg_home(None) {
            assert!(!has_gpg_note(&o, &canonical(&d)), "{o}");
        }
        assert!(!g.agent_running(), "no agent was started in the sandbox");
        assert_eq!(g.entries(), before, "nothing written in the home");
    }
}

/// The same script also writing to a folder outside the write folders:
/// that refusal is handled as it always was (asked about, and with a yes
/// the command runs again with it), and GPG's still gets its note; the
/// GPG home is never asked about.
#[tokio::test(flavor = "multi_thread")]
async fn another_refusal_beside_gpgs_is_handled_as_always() {
    let Some(g) = Home::made(false) else { return };
    for (env, rec, yes) in both_answers() {
        let ctx = env.ctx();
        g.stop();
        let before = g.entries();
        let d = tempfile::tempdir().unwrap();
        let out = d.path().canonicalize().unwrap();
        std::fs::write(env.root().join("p"), shown(&out)).unwrap();
        signing_script(&env.root(), &g, "echo x > \"$(cat p)/f\"");
        let Some(o) = sandboxed(&ctx, "sh sign.sh && echo SIGNED").await else {
            return;
        };
        assert!(!o.contains("SIGNED"), "yes={yes}: {o}");
        assert_eq!(
            rec.requests(),
            vec![(
                "external_directory".to_string(),
                vec![format!("{}/*", shown(&out))]
            )],
            "yes={yes}: {o}"
        );
        if yes {
            assert!(o.contains("so the command ran again"), "{o}");
            assert!(out.join("f").exists(), "{o}");
        } else {
            assert!(
                o.contains(&format!(
                    "The sandbox refused a write to {}, outside the folders commands may write.",
                    shown(&out.join("f"))
                )),
                "{o}"
            );
            assert!(!out.join("f").exists(), "{o}");
        }
        assert!(has_gpg_note(&o, &g.home), "yes={yes}: {o}");
        assert!(!g.agent_running(), "no agent was started in the sandbox");
        assert_eq!(g.entries(), before, "nothing written in the home");
    }
}

/// Bounded stress: many signs at once through one running agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_inline_signs_at_once() {
    if !supported() {
        return;
    }
    let Some(g) = Home::new() else { return };
    g.start();
    let g = Arc::new(g);
    let (env, _) = allow_all();
    let env = Arc::new(env);
    let mut tasks = Vec::new();
    for _ in 0..12 {
        let (env, g) = (env.clone(), g.clone());
        tasks.push(tokio::spawn(async move {
            let ctx = env.ctx();
            let o = sandboxed(&ctx, &g.sign("inline")).await.unwrap();
            assert!(o.contains("SIGNED"), "{o}");
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
}
