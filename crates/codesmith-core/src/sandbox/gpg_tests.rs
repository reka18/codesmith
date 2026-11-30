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
}

/// A home inside a folder the command may write anyway (a new one in
/// the project, a test's in `$TMPDIR`) needs no keyring and adds no write
/// entry, but its private keys are still protected.
#[test]
fn a_home_inside_the_project_is_protected_and_adds_no_write() {
    let proj = tempfile::tempdir().unwrap();
    let root = proj.path().canonicalize().unwrap();
    let h = root.join("testhome");
    let s = Settings::default();
    let homes = [h.clone()];
    let without = policy(&inputs(Some(&root), &[], None, &[], &s)).unwrap();
    let with = policy(&inputs(Some(&root), &[], None, &homes, &s)).unwrap();
    assert_eq!(
        check_gpg_homes(&inputs(Some(&root), &[], None, &homes, &s)).unwrap(),
        Ok(())
    );
    let env_files = |p: &Policy| {
        p.write
            .iter()
            .filter(|w| !w.starts_with(&root))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(env_files(&with), env_files(&without));
    assert!(with.refuses_read(&h.join("private-keys-v1.d/K.key")));
    assert!(
        with.writes(&h.join("pubring.kbx")),
        "the project stays writable"
    );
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
        lock: false,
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
        lock: true,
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

// ---------- through the shell tool, with a real gpg ----------

/// A throwaway GPG home with a key, made outside the sandbox (which
/// leaves its agent running), in a short folder: a Unix socket's path
/// has a length limit.
struct Home {
    _dir: tempfile::TempDir,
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
        let gpg = crate::shell_select::executable("gpg")?;
        crate::shell_select::executable("gpgconf")?;
        let dir = tempfile::Builder::new()
            .prefix("sbg")
            .tempdir_in("/tmp")
            .ok()?;
        let home = dir.path().canonicalize().ok()?.join("h");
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
    for (home, why) in [
        ("~", "home folder"),
        ("$HOME", "home folder"),
        ("/", "home folder"),
        ("..", "home folder"),
        ("~/.ssh", "protects"),
        ("\"$HOME/.gnupg/private-keys-v1.d\"", "protects"),
        ("/tmp", "shared folder"),
    ] {
        // `..` from the project is its parent: a temp folder here, so
        // only checked where that parent is the home folder or above.
        if home == ".." {
            let parent = env.root().parent().map(canonical);
            let h = dirs::home_dir().map(|h| canonical(&h));
            if !matches!((parent, h), (Some(p), Some(h)) if h.starts_with(&p)) {
                continue;
            }
        }
        let cmd = format!("touch ran; GNUPGHOME={home} gpg -k");
        if let Some(o) = sandboxed(&ctx, &cmd).await {
            assert!(o.starts_with("Not run: GNUPGHOME="), "{home}: {o}");
            assert!(o.contains(why), "{home}: {o}");
            assert!(!marker.exists(), "{home}: nothing ran");
        }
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
