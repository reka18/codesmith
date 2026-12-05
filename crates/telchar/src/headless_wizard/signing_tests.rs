//! Signing tests in throwaway GPG homes (never the user's): skipped when
//! gpg isn't installed, unless `TELCHAR_REQUIRE_GPG=1`, which makes a
//! missing gpg a failure. Every home is told never to open a pinentry, so
//! nothing pops up; passphrases go in through gpg's loopback.

use super::*;

/// Whether gpg (and git) can run here; panics without them when required.
pub(crate) fn have_gpg() -> bool {
    let ok = Command::new("gpg")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok && std::env::var("TELCHAR_REQUIRE_GPG").as_deref() == Ok("1") {
        panic!("gpg isn't installed, and TELCHAR_REQUIRE_GPG=1 requires it");
    }
    if !ok {
        eprintln!("skipped: gpg isn't installed");
    }
    ok
}

/// A throwaway GPG home that never asks through a pinentry, and stops its
/// agent when dropped.
pub(crate) struct Home {
    pub gpg: Gpg,
    pub dir: PathBuf,
}

impl Drop for Home {
    fn drop(&mut self) {
        self.gpg.kill_agent();
    }
}

pub(crate) fn home(base: &Path, name: &str) -> Home {
    let dir = base.join(name);
    let mut gpg = new_home(&dir).unwrap();
    std::fs::write(dir.join("gpg.conf"), "pinentry-mode error\n").unwrap();
    gpg.unlock = vec![
        "--pinentry-mode".into(),
        "loopback".into(),
        "--passphrase".into(),
        "pw".into(),
    ];
    Home { gpg, dir }
}

/// A primary key that can only certify, with the passphrase `pw` and an
/// encryption subkey (which must never reach the agent): its fingerprint.
pub(crate) fn primary(h: &Home) -> String {
    let run = |args: &[&str]| {
        let out = h
            .gpg
            .cmd()
            .args([
                "--batch",
                "--pinentry-mode",
                "loopback",
                "--passphrase",
                "pw",
            ])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&[
        "--quick-gen-key",
        "Test Owner <owner@example.invalid>",
        "ed25519",
        "cert",
        "1y",
    ]);
    let fpr = h.gpg.primaries().unwrap()[0].fpr.clone();
    run(&["--quick-add-key", &fpr, "cv25519", "encr", "1y"]);
    fpr
}

/// A short base folder (gpg's sockets need short paths).
pub(crate) fn base() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("tg").tempdir().unwrap()
}

#[test]
fn colon_listings_parse_stubs_subkeys_and_capabilities() {
    let out = "\
sec:u:255:22:83E5E071C69E4522:1:2::u:::cSC:::#::ed25519:::0:
fpr:::::::::08762F4CC27A95A7D7A5916483E5E071C69E4522:
grp:::::::::AAAA:
uid:u::::1::HASH::Test Owner \\x3cowner@example.invalid\\x3e::::::::::0:
ssb:u:255:22:88EBAC7F699AD7FF:1:2:::::s:::+::ed25519::
fpr:::::::::568F7E9477BE20536F2E1E4888EBAC7F699AD7FF:
ssb:e:255:18:1111111111111111:1:2:::::e:::+::cv25519::
fpr:::::::::2222222222222222222222222222222222222222:
";
    let k = parse_colons(out);
    assert_eq!(k.len(), 3);
    assert!(!k[0].sub && !k[0].secret && !k[0].can_sign);
    assert_eq!(k[0].uid, "Test Owner <owner@example.invalid>");
    assert!(k[1].sub && k[1].secret && k[1].can_sign && !k[1].unusable);
    assert_eq!(k[1].primary, "08762F4CC27A95A7D7A5916483E5E071C69E4522");
    assert_eq!(k[1].uid, k[0].uid);
    assert!(
        k[2].unusable && !k[2].can_sign,
        "expired, and only encrypts"
    );
}

#[test]
fn a_bad_fingerprint_never_reaches_gpg() {
    let g = Gpg::new("/nonexistent/gpg", None);
    for bad in ["", "--batch", "zz", "0123", "ABCD!; rm -rf /"] {
        assert!(g.add_signing_subkey(bad, false).is_err(), "{bad}");
        assert!(g.remove_passphrase(bad, "pw").is_err(), "{bad}");
        assert!(g.trust(bad).is_err(), "{bad}");
    }
    let to = Gpg::new("/nonexistent/gpg", None);
    assert!(g.export_subkey_into("not-hex", &to, false).is_err());
    assert!(g
        .remove_passphrase("0123456789ABCDEF", "two\nlines")
        .is_err());
}

#[test]
fn a_subkey_of_the_users_key_reaches_the_agent_alone_without_a_passphrase() {
    if !have_gpg() {
        return;
    }
    let b = base();
    let user = home(b.path(), "u");
    let agent = home(b.path(), "a");
    let fpr = primary(&user);
    let sub = user.gpg.add_signing_subkey(&fpr, false).unwrap();
    assert_ne!(sub, fpr);
    user.gpg
        .export_subkey_into(&sub, &agent.gpg, false)
        .unwrap();

    // The agent's home has the subkey's secret and nothing else: the
    // primary is a stub (`sec#`), the encryption subkey isn't there.
    let keys = agent.gpg.secret_keys().unwrap();
    let p = keys.iter().find(|k| !k.sub).unwrap();
    assert_eq!(p.fpr, fpr);
    assert!(
        !p.secret,
        "the primary's secret must not be copied: {keys:?}"
    );
    let subs: Vec<&SecretKey> = keys.iter().filter(|k| k.sub && k.secret).collect();
    assert_eq!(subs.len(), 1, "{keys:?}");
    assert_eq!(subs[0].fpr, sub);
    let listing = String::from_utf8(
        agent
            .gpg
            .cmd()
            .args(["-K"])
            .stdin(Stdio::null())
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(listing.contains("sec#"), "{listing}");

    // Its copy still has the passphrase until it's removed.
    assert!(!agent.gpg.signs_unattended(&sub));
    assert_eq!(
        agent.gpg.remove_passphrase(&sub, "wrong"),
        Err("that passphrase is wrong".into())
    );
    agent.gpg.remove_passphrase(&sub, "pw").unwrap();
    assert!(
        agent.gpg.signs_unattended(&sub),
        "no passphrase, no pinentry"
    );
    // The user's own key keeps its passphrase.
    assert!(!user.gpg.signs_unattended(&sub));
    assert_eq!(agent.gpg.signing_key(), Some(sub.clone()));

    // A test commit signed with no terminal verifies, by that subkey.
    agent.gpg.trust(&fpr).unwrap();
    test_commit(
        &agent.gpg,
        &agent.dir,
        &sub,
        "Agent",
        "agent@example.invalid",
    )
    .unwrap();
    assert!(republish_command(&fpr).contains(&fpr));
}

#[test]
fn the_test_commit_fails_when_the_key_needs_a_passphrase() {
    if !have_gpg() {
        return;
    }
    let b = base();
    let user = home(b.path(), "u");
    let agent = home(b.path(), "a");
    let fpr = primary(&user);
    let sub = user.gpg.add_signing_subkey(&fpr, false).unwrap();
    user.gpg
        .export_subkey_into(&sub, &agent.gpg, false)
        .unwrap();
    let e = test_commit(
        &agent.gpg,
        &agent.dir,
        &sub,
        "Agent",
        "agent@example.invalid",
    )
    .unwrap_err();
    assert!(
        e.contains("git commit failed") || e.contains("isn't good"),
        "{e}"
    );
    // A key the home doesn't have fails too.
    agent.gpg.remove_passphrase(&sub, "pw").unwrap();
    let e = test_commit(
        &agent.gpg,
        &agent.dir,
        "0123456789ABCDEF0123456789ABCDEF01234567",
        "Agent",
        "agent@example.invalid",
    )
    .unwrap_err();
    assert!(!e.is_empty());
}

#[test]
fn an_armored_key_file_imports_and_a_wrong_one_is_refused() {
    if !have_gpg() {
        return;
    }
    let b = base();
    let user = home(b.path(), "u");
    let fpr = primary(&user);
    let sub = user.gpg.add_signing_subkey(&fpr, false).unwrap();
    // The user exports it to a file of their own.
    let out = user
        .gpg
        .cmd()
        .args(&user.gpg.unlock)
        .args([
            "--batch",
            "--armor",
            "--export-secret-subkeys",
            &format!("{sub}!"),
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success());
    let file = b.path().join("agent-key.asc");
    std::fs::write(&file, &out.stdout).unwrap();

    let agent = home(b.path(), "a");
    assert_eq!(agent.gpg.import_file(&file).unwrap(), sub);
    agent.gpg.remove_passphrase(&sub, "pw").unwrap();
    agent.gpg.trust(&fpr).unwrap();
    test_commit(
        &agent.gpg,
        &agent.dir,
        &sub,
        "Agent",
        "agent@example.invalid",
    )
    .unwrap();
    assert!(file.exists(), "the file is never removed here");

    // A public key, plain text, a folder and a missing file are refused.
    let public = b.path().join("public.asc");
    let out = user
        .gpg
        .cmd()
        .args(["--batch", "--armor", "--export", &fpr])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    std::fs::write(&public, &out.stdout).unwrap();
    let other = home(b.path(), "o");
    let e = other.gpg.import_file(&public).unwrap_err();
    assert!(e.contains("isn't an armored secret key"), "{e}");
    let text = b.path().join("notes.txt");
    std::fs::write(&text, "hello").unwrap();
    assert!(other.gpg.import_file(&text).is_err());
    assert!(check_key_file(&text).is_err());
    assert!(check_key_file(b.path()).is_err());
    assert!(check_key_file(&b.path().join("missing.asc")).is_err());
    // A secret key block that's broken.
    let broken = b.path().join("broken.asc");
    std::fs::write(
        &broken,
        "-----BEGIN PGP PRIVATE KEY BLOCK-----\n\nnot a key\n-----END PGP PRIVATE KEY BLOCK-----\n",
    )
    .unwrap();
    assert!(other.gpg.import_file(&broken).is_err());
    assert_eq!(other.gpg.signing_key(), None);
}
