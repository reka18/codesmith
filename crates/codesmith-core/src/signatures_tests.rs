//! The signature check of `codesmith run`: the header classifier (with a
//! bounded property test), the judgement, and the whole check against
//! fixture repositories whose commits carry each kind of signature. The
//! signatures are dummy armour written straight into commit objects
//! (`git hash-object -t commit`): nothing verifies them, so no key is
//! needed. Fixture git never signs (`commit.gpgsign=false`). Where a key
//! matters, the signature is built here with chosen issuer subpackets or
//! an SSHSIG blob around a made-up public key: no real key is used.
//!
//! The check's own git runs with `GIT_CONFIG_GLOBAL` and `GIT_CONFIG_SYSTEM`
//! pointing at test files, `HOME` at a temporary folder and
//! `GIT_COMMITTER_EMAIL` cleared, and the environment it reads
//! (`GIT_CONFIG_COUNT`, ...) is a test's map ([`isolated`]), so nothing here
//! depends on the machine's git config or environment.

use super::*;
use std::path::Path;

const ME: &str = "t@example.com";
const OTHER: &str = "other@example.com";

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A history commit's date: well before any run.
fn old(i: i64) -> i64 {
    now() - 100_000 + i
}

fn git_available() -> bool {
    crate::git::fixture()
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

macro_rules! need_git {
    () => {
        if !git_available() {
            eprintln!("skipped: git is not installed");
            return;
        }
    };
}

/// Plain git for fixtures: never signs, no system config.
fn fx(dir: &Path, args: &[&str]) -> String {
    fx_input(dir, args, b"")
}

fn fx_input(dir: &Path, args: &[&str], input: &[u8]) -> String {
    let mut c = crate::git::fixture();
    c.current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
        ])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    let mut w = child.stdin.take().unwrap();
    let input = input.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = w.write_all(&input);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The `gpgsig` header lines for a kind (dummy armour), or none.
fn armour(kind: Kind) -> &'static str {
    match kind {
        Kind::Gpg => "gpgsig -----BEGIN PGP SIGNATURE-----\n \n iQEzBAABCAAdFiEE\n -----END PGP SIGNATURE-----\n",
        Kind::Ssh => "gpgsig -----BEGIN SSH SIGNATURE-----\n U1NIU0lHAAAAAQ==\n -----END SSH SIGNATURE-----\n",
        Kind::X509 => "gpgsig -----BEGIN SIGNED MESSAGE-----\n MIAGCSqGSIb3DQEH\n -----END SIGNED MESSAGE-----\n",
        Kind::Other => "gpgsig -----BEGIN SOMETHING ELSE-----\n AAAA\n -----END SOMETHING ELSE-----\n",
        Kind::Unsigned => "",
    }
}

/// A raw commit object's text.
fn raw(tree: &str, parents: &[&str], kind: Kind, email: &str, time: i64, msg: &str) -> String {
    let mut s = format!("tree {tree}\n");
    for p in parents {
        s.push_str(&format!("parent {p}\n"));
    }
    let name = if email == WEB_FLOW { "GitHub" } else { "T" };
    s.push_str(&format!("author T <{ME}> {time} +0000\n"));
    s.push_str(&format!("committer {name} <{email}> {time} +0000\n"));
    s.push_str(armour(kind));
    s.push('\n');
    s.push_str(msg);
    s.push('\n');
    s
}

struct Repo {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    dir: PathBuf,
    tree: String,
}

impl Repo {
    fn new() -> Repo {
        Self::init(&[])
    }

    fn init(extra: &[&str]) -> Repo {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let dir = root.join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        let mut args = vec!["init", "-q", "-b", "main"];
        args.extend(extra);
        fx(&dir, &args);
        fx(&dir, &["config", "user.email", ME]);
        fx(&dir, &["config", "user.name", "T"]);
        let tree = fx(&dir, &["mktree"]);
        Repo {
            _tmp: tmp,
            root,
            dir,
            tree,
        }
    }

    fn git(&self, args: &[&str]) -> String {
        fx(&self.dir, args)
    }

    /// Write a commit object; its id.
    fn object(&self, parents: &[&str], kind: Kind, email: &str, time: i64, msg: &str) -> String {
        let text = raw(&self.tree, parents, kind, email, time, msg);
        fx_input(
            &self.dir,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            text.as_bytes(),
        )
    }

    fn head(&self) -> Option<String> {
        let out = crate::git::fixture()
            .current_dir(&self.dir)
            .args(["rev-parse", "-q", "--verify", "HEAD"])
            .output()
            .unwrap();
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// Commit on `HEAD` (whatever it points at); the new id.
    fn commit(&self, kind: Kind, email: &str, time: i64, msg: &str) -> String {
        let parents: Vec<String> = self.head().into_iter().collect();
        let p: Vec<&str> = parents.iter().map(String::as_str).collect();
        let id = self.object(&p, kind, email, time, msg);
        self.git(&["update-ref", "HEAD", &id]);
        id
    }

    /// `n` commits of `kind` by `email`, dated before any run.
    fn history(&self, kind: Kind, email: &str, n: i64) {
        for i in 0..n {
            self.commit(kind, email, old(i), &format!("history {i}"));
        }
    }
}

/// A [`Setup`] that reads nothing of the machine's: the global config is
/// `home/.gitconfig` (created empty), there's no system config, `HOME` is
/// `home`, git's identity variables are cleared, the environment the check
/// reads is `vars` (and `HOME`), and keys are remembered in `home/store`.
fn isolated(home: &Path, vars: &[(&str, &str)]) -> Setup {
    std::fs::create_dir_all(home).unwrap();
    let global = home.join(".gitconfig");
    if !global.exists() {
        std::fs::write(&global, "").unwrap();
    }
    let p = |p: &Path| Some(p.display().to_string());
    let mut env: BTreeMap<String, String> = vars
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    env.insert("HOME".into(), home.display().to_string());
    Setup {
        git_env: vec![
            ("GIT_CONFIG_GLOBAL".into(), p(&global)),
            (
                "GIT_CONFIG_SYSTEM".into(),
                p(&home.join("system-gitconfig")),
            ),
            ("GIT_CONFIG_NOSYSTEM".into(), Some("1".into())),
            ("HOME".into(), p(home)),
            ("XDG_CONFIG_HOME".into(), p(&home.join(".config"))),
            ("GIT_COMMITTER_EMAIL".into(), None),
            ("GIT_COMMITTER_NAME".into(), None),
            ("GIT_AUTHOR_EMAIL".into(), None),
            ("GIT_AUTHOR_NAME".into(), None),
            ("EMAIL".into(), None),
        ],
        vars: Some(env),
        store: Some(home.join("store")),
    }
}

/// A home shared by the tests that don't remember keys.
fn shared_home() -> &'static Path {
    static HOME: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    HOME.get_or_init(|| tempfile::tempdir().unwrap()).path()
}

/// [`start`] with an [`isolated`] setup that remembers nothing.
fn begin(dir: &Path) -> Option<Snapshot> {
    let mut setup = isolated(shared_home(), &[]);
    setup.store = None;
    start_with(dir, setup)
}

fn ids(e: &[&str]) -> BTreeSet<String> {
    e.iter().map(|s| s.to_string()).collect()
}

fn c(kind: Kind, email: Option<&str>, time: Option<i64>) -> Commit {
    Commit {
        id: "a".repeat(40),
        kind,
        key: None,
        email: email.map(str::to_string),
        time,
    }
}

// --- The classifier ----------------------------------------------------

#[test]
fn each_armour_is_its_kind() {
    for k in [
        Kind::Gpg,
        Kind::Ssh,
        Kind::X509,
        Kind::Other,
        Kind::Unsigned,
    ] {
        let r = raw(&"0".repeat(40), &[], k, ME, 1, "m");
        assert_eq!(classify(r.as_bytes()), k, "{r}");
    }
    assert_eq!(Kind::of_armour(b"-----BEGIN PGP MESSAGE-----"), Kind::Gpg);
    assert_eq!(Kind::of_armour(b""), Kind::Other);
    // The SHA-256 field counts too.
    let r =
        "tree x\ncommitter T <t@e> 1 +0000\ngpgsig-sha256 -----BEGIN SSH SIGNATURE-----\n a\n\nm\n";
    assert_eq!(classify(r.as_bytes()), Kind::Ssh);
}

#[test]
fn a_header_line_in_the_message_is_never_read() {
    let r = raw(
        &"0".repeat(40),
        &[],
        Kind::Unsigned,
        ME,
        1,
        "subject\n\ngpgsig -----BEGIN PGP SIGNATURE-----\ncommitter X <x@x> 9 +0000",
    );
    let c = parse("a", r.as_bytes());
    assert_eq!(c.kind, Kind::Unsigned);
    assert_eq!(c.email.as_deref(), Some(ME));
    assert_eq!(c.time, Some(1));
    // A mergetag's embedded signature is not the commit's.
    let r = "tree x\nmergetag object y\n type commit\n -----BEGIN PGP SIGNATURE-----\n -----END PGP SIGNATURE-----\ncommitter T <t@e> 1 +0000\n\nm\n";
    assert_eq!(classify(r.as_bytes()), Kind::Unsigned);
}

#[test]
fn malformed_and_empty_objects() {
    assert_eq!(classify(b""), Kind::Unsigned);
    let c = parse("a", b"committer nobody\n\n");
    assert_eq!((c.email, c.time), (None, None));
    let c = parse("a", b"committer N <> 12 +0000\n");
    assert_eq!((c.email, c.time), (None, Some(12)));
    let c = parse("a", b"committer N <MiXeD@Example.COM> x +0000\n");
    assert_eq!(c.email.as_deref(), Some("mixed@example.com"));
    assert_eq!(c.time, None);
    let c = parse("a", b"committer N <a@b\n");
    assert_eq!((c.email, c.time), (None, None));
    // Not UTF-8.
    let c = parse("a", b"committer \xff <\xfe@x> 5 +0000\ngpgsig \xff\n\n");
    assert_eq!(c.kind, Kind::Other);
    assert_eq!(c.time, Some(5));
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[self.below(xs.len())]
    }
}

/// For random headers and messages: the kind is the first `gpgsig` (or
/// `gpgsig-sha256`) field's armour in the header, or unsigned without one;
/// nothing in the message changes it; and random bytes never panic.
#[test]
fn property_the_kind_is_the_first_signature_field_in_the_header() {
    const LINES: &[&str] = &[
        "tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        "parent 4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        "author A <a@x> 1 +0000",
        "committer C <c@x> 2 +0000",
        "encoding ISO-8859-1",
        "mergetag object 4b825dc6",
        " -----BEGIN PGP SIGNATURE-----",
        " -----BEGIN SSH SIGNATURE-----",
        "gpgsigx -----BEGIN SSH SIGNATURE-----",
        " gpgsig -----BEGIN SSH SIGNATURE-----",
    ];
    const SIGS: &[(&str, Kind)] = &[
        ("-----BEGIN PGP SIGNATURE-----", Kind::Gpg),
        ("-----BEGIN PGP MESSAGE-----", Kind::Gpg),
        ("-----BEGIN SSH SIGNATURE-----", Kind::Ssh),
        ("-----BEGIN SIGNED MESSAGE-----", Kind::X509),
        ("-----BEGIN NONSENSE-----", Kind::Other),
        ("", Kind::Other),
    ];
    const BODY: &[&str] = &[
        "gpgsig -----BEGIN PGP SIGNATURE-----",
        "gpgsig -----BEGIN SSH SIGNATURE-----",
        "gpgsig-sha256 -----BEGIN SIGNED MESSAGE-----",
        "",
        "committer Evil <evil@x> 99 +0000",
        "\x1b]0;title\x07",
    ];
    let mut r = Rng(0x5eed_51c0_0000_0072);
    let mut signed = 0;
    for _ in 0..2000 {
        let mut header = String::new();
        let mut expect = Kind::Unsigned;
        for _ in 0..r.below(8) {
            if r.below(4) == 0 {
                let (armour, k) = SIGS[r.below(SIGS.len())];
                let field = r.pick(&["gpgsig", "gpgsig-sha256"]);
                header.push_str(&format!("{field} {armour}\n x\n"));
                if expect == Kind::Unsigned {
                    expect = k;
                }
            } else {
                header.push_str(r.pick(LINES));
                header.push('\n');
            }
        }
        let mut body = String::new();
        for _ in 0..r.below(5) {
            body.push_str(r.pick(BODY));
            body.push('\n');
        }
        let text = format!("{header}\n{body}");
        assert_eq!(classify(text.as_bytes()), expect, "{text:?}");
        // The same header with any other message.
        let text2 = format!("{header}\nplain\n");
        assert_eq!(classify(text2.as_bytes()), expect);
        if expect != Kind::Unsigned {
            signed += 1;
        }
        // Random bytes: no panic.
        let bytes: Vec<u8> = (0..r.below(300)).map(|_| r.next() as u8).collect();
        let _ = parse("x", &bytes);
    }
    assert!(signed > 500, "only {signed} signed cases");
}

// --- The judgement -----------------------------------------------------

#[test]
fn the_baseline_needs_a_majority_of_at_least_three() {
    let me = ids(&[ME]);
    let k = |ks: &[Kind]| -> Vec<Commit> { ks.iter().map(|k| c(*k, Some(ME), Some(1))).collect() };
    use Kind::*;
    assert_eq!(baseline(&k(&[Gpg, Gpg, Gpg]), &me), Some(Gpg));
    assert_eq!(baseline(&k(&[Gpg, Gpg]), &me), None, "fewer than three");
    assert_eq!(baseline(&k(&[]), &me), None);
    assert_eq!(baseline(&k(&[Gpg, Gpg, Ssh, Ssh]), &me), None, "a tie");
    assert_eq!(
        baseline(&k(&[Gpg, Ssh, Unsigned]), &me),
        None,
        "no majority"
    );
    assert_eq!(baseline(&k(&[Ssh, Gpg, Ssh]), &me), Some(Ssh));
    // Only the newest BASELINE_USE count.
    let mut v = k(&[Ssh; BASELINE_USE]);
    v.extend(k(&[Gpg; 100]));
    assert_eq!(baseline(&v, &me), Some(Ssh));
    // GitHub's and other people's commits never count.
    let mut v: Vec<Commit> = (0..10).map(|_| c(Gpg, Some(WEB_FLOW), Some(1))).collect();
    v.extend((0..10).map(|_| c(Unsigned, Some(OTHER), Some(1))));
    v.extend(k(&[Ssh, Ssh, Ssh]));
    assert_eq!(baseline(&v, &me), Some(Ssh));
    // Without a known identity, everyone's but GitHub's count.
    assert_eq!(baseline(&v, &BTreeSet::new()), Some(Unsigned));
}

#[test]
fn a_run_commit_is_dated_in_the_run_yours_and_not_githubs() {
    let me = ids(&[ME]);
    let t = 1_000_000;
    assert!(made_in_run(&c(Kind::Ssh, Some(ME), Some(t)), &me, t));
    assert!(made_in_run(
        &c(Kind::Ssh, Some(ME), Some(t - SLACK_SECS)),
        &me,
        t
    ));
    assert!(!made_in_run(
        &c(Kind::Ssh, Some(ME), Some(t - SLACK_SECS - 1)),
        &me,
        t
    ));
    assert!(!made_in_run(&c(Kind::Ssh, Some(OTHER), Some(t)), &me, t));
    assert!(!made_in_run(&c(Kind::Gpg, Some(WEB_FLOW), Some(t)), &me, t));
    assert!(!made_in_run(
        &c(Kind::Gpg, Some(WEB_FLOW), Some(t)),
        &BTreeSet::new(),
        t
    ));
    // What can't be read is counted, so it can't hide a commit.
    assert!(made_in_run(&c(Kind::Ssh, None, None), &me, t));
    assert!(made_in_run(
        &c(Kind::Ssh, Some(OTHER), Some(t)),
        &BTreeSet::new(),
        t
    ));
}

#[test]
fn the_message_names_a_few_commits_per_kind_and_escapes_ref_names() {
    let commit = |n: u8, kind| Flagged {
        id: format!("{n}{}", "0".repeat(39)),
        kind,
        key: None,
        reason: Reason::Kind,
    };
    let mut m = Mismatch {
        expected: Expected {
            kind: Kind::Gpg,
            source: Source::History,
            key: None,
        },
        config_changed: false,
        commits: (1..=5).map(|n| commit(n, Kind::Ssh)).collect(),
        refs: vec![
            "refs/heads/feat\u{202e}txt.exe".into(),
            "refs/remotes/origin/x\x1b[31m".into(),
            "HEAD".into(),
            "refs/tags/v1".into(),
        ],
        checked: 5,
        capped: false,
    };
    m.commits.push(commit(9, Kind::Unsigned));
    let s = m.message();
    assert!(
        s.contains("your recent commits in this repository are signed with GPG."),
        "{s}"
    );
    assert!(
        s.contains("SSH: 1000000, 2000000, 3000000 and 2 more; unsigned: 9000000"),
        "{s}"
    );
    assert!(s.contains("feat\\u{202e}txt.exe"), "{s}");
    assert!(s.contains("origin/x\\x1b[31m"), "{s}");
    assert!(s.contains("and 1 more)"), "{s}");
    assert!(!s.contains('\x1b') && !s.contains('\u{202e}'), "{s}");
    assert!(!s.contains("checked"), "{s}");
    m.capped = true;
    m.checked = MAX_NEW;
    assert!(m
        .message()
        .ends_with("Only the newest 200 new commits were checked."));
    let j = m.json();
    assert_eq!(j["type"], "warning");
    assert_eq!(j["kind"], "signature_mismatch");
    assert_eq!(j["expected_kind"], "gpg");
    assert_eq!(j["source"], "history");
    assert_eq!(j["expected_key"], Value::Null);
    assert_eq!(j["commits"][0]["signature"], "ssh");
    assert_eq!(j["commits"][5]["signature"], "unsigned");
    assert_eq!(j["commits"].as_array().unwrap().len(), 6);
    assert_eq!(j["capped"], true);
    // JSON carries the ref names as data, escaped by JSON itself.
    assert!(!j.to_string().contains('\x1b'));
}

#[test]
fn identities_from_the_environment() {
    let env: BTreeMap<&str, &str> = [
        ("GIT_CONFIG_COUNT", "4"),
        ("GIT_CONFIG_KEY_0", "user.name"),
        ("GIT_CONFIG_VALUE_0", "T"),
        ("GIT_CONFIG_KEY_1", "user.email"),
        ("GIT_CONFIG_VALUE_1", " Me@Example.com "),
        ("GIT_CONFIG_KEY_2", "Committer.Email"),
        ("GIT_CONFIG_VALUE_2", "c@example.com"),
        ("GIT_CONFIG_KEY_3", "user.email"),
    ]
    .into();
    let got = env_identities(|k| env.get(k).map(|v| v.to_string()));
    assert_eq!(got, ["me@example.com", "c@example.com"]);
    assert!(env_identities(|_| None).is_empty());
    assert!(env_identities(|k| (k == "GIT_CONFIG_COUNT").then(|| "x".into())).is_empty());
    // A huge count is bounded.
    let n = std::sync::atomic::AtomicUsize::new(0);
    env_identities(|k| {
        n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        (k == "GIT_CONFIG_COUNT").then(|| "99999999".into())
    });
    // The count, a key each, and GIT_CONFIG_PARAMETERS.
    assert!(n.into_inner() <= 1002);
}

#[test]
fn parsing_refs_and_worktrees() {
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    let out = format!(
        "commit {a}   refs/heads/main\0\ntag {b} commit {a} refs/tags/v1\0\ntree {b}   refs/tree\0\n\
         tag {b} tag {a} refs/tags/nested\0\ncommit nothex   refs/heads/bad\0\ncommit {a}   refs/heads/with space\0\n"
    );
    let r = parse_refs(out.as_bytes());
    assert_eq!(r.get("refs/heads/main"), Some(&a));
    assert_eq!(r.get("refs/tags/v1"), Some(&a));
    assert_eq!(r.get("refs/heads/with space"), Some(&a));
    assert_eq!(r.len(), 3, "{r:?}");
    let wt = format!(
        "worktree /x\nHEAD {a}\nbranch refs/heads/main\n\nworktree /y\nHEAD {b}\ndetached\n\n\
         worktree /z\nHEAD {}\nbranch refs/heads/unborn\n\nworktree /b\nbare\n\nworktree /q\nHEAD zz\n",
        "0".repeat(40)
    );
    let w = |path: &str, head: Option<&String>, branch: Option<&str>, detached| Worktree {
        path: path.into(),
        head: head.cloned(),
        branch: branch.map(str::to_string),
        detached,
    };
    let expect = [
        w("/x", Some(&a), Some("refs/heads/main"), false),
        w("/y", Some(&b), None, true),
        w("/z", None, Some("refs/heads/unborn"), false),
        w("/b", None, None, false),
        w("/q", None, None, false),
    ];
    assert_eq!(parse_worktrees(wt.as_bytes()), expect);
    // `-z`: a folder with a line feed (or anything else) in its name.
    let z = format!(
        "worktree /x\0HEAD {a}\0branch refs/heads/main\0\0worktree /a\nb\0HEAD {b}\0detached\0\0"
    );
    assert_eq!(
        parse_worktrees(z.as_bytes()),
        [
            w("/x", Some(&a), Some("refs/heads/main"), false),
            w("/a\nb", Some(&b), None, true)
        ]
    );
    assert!(parse_worktrees(b"").is_empty());
    // Fields before any `worktree` line are nobody's.
    assert!(parse_worktrees(format!("HEAD {a}\n").as_bytes()).is_empty());
}

/// Which worktrees are the run's, and which commits belong to others.
#[test]
fn the_runs_worktrees_and_the_others() {
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    let c = "c".repeat(40);
    let wt = |path: &str, head: &String, branch: Option<&str>| Worktree {
        path: path.into(),
        head: Some(head.clone()),
        branch: branch.map(str::to_string),
        detached: branch.is_none(),
    };
    let main = wt("/r", &a, Some("refs/heads/main"));
    let theirs = wt("/r/.worktrees/b", &b, Some("refs/heads/b"));
    let sibling = wt("/s", &c, None);
    let made = wt("/r/.worktrees/new", &c, Some("refs/heads/new"));
    let before = [main.clone(), theirs.clone(), sibling.clone()];
    let now = [main.clone(), theirs.clone(), sibling.clone(), made.clone()];
    // From the main checkout (or a folder in it).
    for here in ["/r", "/r/src"] {
        assert_eq!(
            runs_worktrees(Path::new(here), &before, &now),
            [true, false, false, here == "/r"],
            "{here}"
        );
    }
    // From inside a nested worktree: that one, not the main checkout.
    assert_eq!(
        runs_worktrees(Path::new("/r/.worktrees/b/x"), &before, &now),
        [false, true, false, false]
    );
    // A folder that only shares a prefix isn't inside.
    assert_eq!(
        runs_worktrees(Path::new("/r2"), &before, &now),
        [false, false, false, false]
    );
    // Outside every worktree (a bare repository's subfolder): none.
    assert_eq!(
        runs_worktrees(Path::new("/elsewhere"), &[], &now),
        [false; 4]
    );
    // Others: their HEADs, and the branches checked out in them at the
    // start or the end, at their tips now.
    let d = "d".repeat(40);
    let e = "e".repeat(40);
    let mut start = Tips {
        refs: BTreeMap::new(),
        worktrees: before.to_vec(),
    };
    start
        .worktrees
        .push(wt("/gone", &a, Some("refs/heads/gone")));
    let end = Tips {
        refs: [
            ("refs/heads/main".to_string(), a.clone()),
            ("refs/heads/b".to_string(), b.clone()),
            ("refs/heads/gone".to_string(), d.clone()),
            ("refs/heads/free".to_string(), e.clone()),
        ]
        .into(),
        worktrees: now.to_vec(),
    };
    let o = others(Path::new("/r"), &start, &end);
    assert_eq!(o, [b.clone(), c.clone(), d.clone()].into());
    assert!(!o.contains(&a) && !o.contains(&e));
}

#[test]
fn records_are_bounded_and_resync_at_the_next() {
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    let c = "c".repeat(40);
    // A huge message, never read.
    let mut stream = format!("{a}\ntree x\ncommitter T <t@e> 5 +0000\n\n    ").into_bytes();
    stream.extend(std::iter::repeat_n(b'x', 1 << 20));
    stream.push(0);
    // A huge header (a mergetag) before the signature: read to its end.
    stream.extend(format!("{b}\ntree x\ncommitter T <t@e> 6 +0000\nmergetag object x\n").bytes());
    for _ in 0..20_000 {
        stream.extend(b" yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy\n");
    }
    stream.extend(format!("{}\n    m\n\0", armour(Kind::Ssh).trim_end()).bytes());
    // A single header line longer than any bound, then the signature.
    stream.extend(format!("{c}\ntree x\nweird ").bytes());
    stream.extend(std::iter::repeat_n(b'z', 1 << 20));
    stream.extend(format!("\n{}\n    m\n\0", armour(Kind::Gpg).trim_end()).bytes());
    stream.extend(b"not an id\nx\0trailing without nul");
    let got = read_records(&mut stream.as_slice());
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!((got[0].id.as_str(), got[0].time), (a.as_str(), Some(5)));
    assert_eq!(got[0].kind, Kind::Unsigned);
    assert_eq!((got[1].id.as_str(), got[1].kind), (b.as_str(), Kind::Ssh));
    assert_eq!(got[1].time, Some(6));
    assert_eq!((got[2].id.as_str(), got[2].kind), (c.as_str(), Kind::Gpg));
}

/// However long a line, what's kept of it is bounded, in any chunking.
#[test]
fn a_record_keeps_at_most_one_bounded_line() {
    let mut rec = Record::default();
    rec.feed(b"0000000000000000000000000000000000000001\ntree x\nlong ");
    for _ in 0..1000 {
        rec.feed(&[b'q'; 4096]);
        assert!(rec.line.len() <= MAX_LINE, "{}", rec.line.len());
    }
    rec.feed(b"\ncommitter T <t@e> 7 +0000\ngpgsig -----BEGIN SSH SIGNATURE-----\n");
    // Fed a byte at a time.
    for b in b"\nmessage\n" {
        rec.feed(&[*b]);
    }
    assert!(rec.scan.done);
    let c = rec.finish().unwrap();
    assert_eq!((c.kind, c.time), (Kind::Ssh, Some(7)));
    // A record with no line feed at all, or no id.
    assert!(Record::default().finish().is_none());
    let mut r = Record::default();
    r.feed(&[b'a'; 40]);
    assert_eq!(r.finish().unwrap().kind, Kind::Unsigned);
}

/// A command still running at the deadline is killed, and the check goes
/// on without its answer, every time.
#[test]
fn stress_a_command_past_the_deadline_is_stopped() {
    for _ in 0..10 {
        let mut c = Command::new("sh");
        c.args(["-c", "exec sleep 30"]);
        let t = Instant::now();
        let got = run(
            c,
            Vec::new(),
            Instant::now() + Duration::from_millis(50),
            |r| {
                let mut v = Vec::new();
                let _ = r.read_to_end(&mut v);
                v
            },
        );
        assert!(got.is_none());
        assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    }
    // A deadline already past.
    let mut c = Command::new("sh");
    c.args(["-c", "exec sleep 30"]);
    assert!(output(c, Vec::new(), Instant::now()).is_none());
}

// --- Against real repositories -----------------------------------------

/// The check over a run that does `during` in a repository with a GPG
/// history of yours.
fn gpg_repo() -> Repo {
    let r = Repo::new();
    r.history(Kind::Gpg, ME, 6);
    r
}

#[test]
fn ssh_after_a_gpg_history_warns() {
    need_git!();
    let r = gpg_repo();
    let s = begin(&r.dir).unwrap();
    let id = r.commit(Kind::Ssh, ME, now(), "agent work");
    let m = s.finish().warning.expect("a warning");
    assert_eq!(m.expected.kind, Kind::Gpg);
    assert_eq!(
        m.commits,
        [Flagged {
            id: id.clone(),
            kind: Kind::Ssh,
            key: None,
            reason: Reason::Kind,
        }]
    );
    assert_eq!(m.refs, ["refs/heads/main"]);
    assert!(!m.capped);
    let msg = m.message();
    assert!(msg.contains(&format!("SSH: {}", &id[..7])), "{msg}");
    assert!(
        msg.contains("are signed with GPG.") && msg.contains("(at main)."),
        "{msg}"
    );
}

#[test]
fn unsigned_after_signed_warns_and_only_the_odd_ones_are_named() {
    need_git!();
    let r = gpg_repo();
    let s = begin(&r.dir).unwrap();
    let good = r.commit(Kind::Gpg, ME, now(), "signed");
    let bad = r.commit(Kind::Unsigned, ME, now(), "unsigned");
    let x = r.commit(Kind::X509, ME, now(), "x509");
    let m = s.finish().warning.unwrap();
    let named: Vec<&str> = m.commits.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(named, [x.as_str(), bad.as_str()]);
    assert!(!named.contains(&good.as_str()));
    assert_eq!(m.commits[1].kind, Kind::Unsigned);
    assert_eq!(m.checked, 3);
}

#[test]
fn the_same_kind_does_not_warn() {
    need_git!();
    for kind in [Kind::Gpg, Kind::Ssh, Kind::Unsigned] {
        let r = Repo::new();
        r.history(kind, ME, 5);
        let s = begin(&r.dir).unwrap();
        r.commit(kind, ME, now(), "same");
        assert_eq!(s.finish().warning, None, "{kind:?}");
    }
    // Nothing committed at all.
    let r = gpg_repo();
    let s = begin(&r.dir).unwrap();
    assert_eq!(s.finish().warning, None);
}

/// A repository merged on github.com: its `main` is GitHub's GPG-signed
/// commits, and yours (SSH) are on the branches. GitHub's never count.
#[test]
fn githubs_web_flow_commits_are_left_out_of_the_baseline() {
    need_git!();
    let r = Repo::new();
    r.history(Kind::Gpg, WEB_FLOW, 3);
    r.git(&["branch", "feature"]);
    r.git(&["symbolic-ref", "HEAD", "refs/heads/feature"]);
    r.history(Kind::Ssh, ME, 4);
    r.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
    r.history(Kind::Gpg, WEB_FLOW, 20);
    // With no identity known, so the web-flow rule alone leaves GitHub's
    // commits out (with one, they aren't yours anyway).
    let nobody = |_: &Path, _: Instant| BTreeSet::new();
    for known in [true, false] {
        let finish = |s: &Snapshot| {
            if known {
                s.finish().warning
            } else {
                s.finish_with(nobody).warning
            }
        };
        // Your SSH commit: as before, no warning.
        let s = begin(&r.dir).unwrap();
        r.commit(Kind::Ssh, ME, now(), "mine");
        assert_eq!(finish(&s), None, "known: {known}");
        // A GPG one: unlike yours.
        let s = begin(&r.dir).unwrap();
        let id = r.commit(Kind::Gpg, ME, now(), "odd");
        let m = finish(&s).unwrap();
        assert_eq!(m.expected.kind, Kind::Ssh);
        assert_eq!(m.commits[0].id, id);
        // A merge GitHub made during the run, pulled in, doesn't warn.
        let s = begin(&r.dir).unwrap();
        r.commit(Kind::Gpg, WEB_FLOW, now(), "Merge pull request #1");
        assert_eq!(finish(&s), None, "known: {known}");
    }
}

/// A fetch or pull brings in other people's commits, and yours from
/// before the run: none of them is the run's.
#[test]
fn pulled_in_commits_do_not_warn() {
    need_git!();
    let r = gpg_repo();
    let up = r.root.join("upstream");
    fx(
        &r.root,
        &["clone", "-q", r.dir.to_str().unwrap(), "upstream"],
    );
    let upstream = Repo {
        _tmp: tempfile::tempdir().unwrap(),
        root: r.root.clone(),
        dir: up.clone(),
        tree: r.tree.clone(),
    };
    // Someone else's commits during the run, unsigned; yours from before
    // it, SSH (pushed from elsewhere).
    upstream.commit(Kind::Unsigned, OTHER, now(), "theirs");
    upstream.commit(Kind::Ssh, ME, old(500), "mine, earlier");
    upstream.commit(Kind::Unsigned, OTHER, now() + 1, "theirs again");
    let s = begin(&r.dir).unwrap();
    r.git(&[
        "fetch",
        "-q",
        up.to_str().unwrap(),
        "main:refs/remotes/origin/main",
    ]);
    r.git(&["merge", "-q", "--ff-only", "refs/remotes/origin/main"]);
    assert_eq!(s.finish().warning, None);
}

#[test]
fn without_a_baseline_nothing_warns() {
    need_git!();
    // An empty repository: the run's first commits.
    let r = Repo::new();
    let s = begin(&r.dir).unwrap();
    assert!(s.tips.refs.is_empty());
    r.commit(Kind::Ssh, ME, now(), "first");
    r.commit(Kind::Ssh, ME, now(), "second");
    assert_eq!(s.finish().warning, None);
    // Two earlier commits are too few.
    let r = Repo::new();
    r.history(Kind::Gpg, ME, 2);
    let s = begin(&r.dir).unwrap();
    r.commit(Kind::Ssh, ME, now(), "x");
    assert_eq!(s.finish().warning, None);
    // No majority.
    let r = Repo::new();
    r.history(Kind::Gpg, ME, 3);
    r.history(Kind::Ssh, ME, 3);
    let s = begin(&r.dir).unwrap();
    r.commit(Kind::Unsigned, ME, now(), "x");
    assert_eq!(s.finish().warning, None);
    // Only other people's commits.
    let r = Repo::new();
    r.history(Kind::Unsigned, OTHER, 10);
    let s = begin(&r.dir).unwrap();
    r.commit(Kind::Gpg, ME, now(), "x");
    assert_eq!(s.finish().warning, None);
}

#[test]
fn a_branch_made_during_the_run() {
    need_git!();
    let r = gpg_repo();
    let s = begin(&r.dir).unwrap();
    let base = r.head().unwrap();
    let id = r.object(&[&base], Kind::Ssh, ME, now(), "on a new branch");
    r.git(&["update-ref", "refs/heads/agent/new", &id]);
    // A branch with no new commit is nothing.
    r.git(&["branch", "agent/empty"]);
    let m = s.finish().warning.unwrap();
    assert_eq!(m.commits[0].id, id);
    assert_eq!(m.refs, ["refs/heads/agent/new"]);
    assert!(m.message().contains("(at agent/new)"));
}

#[test]
fn an_amended_commit() {
    need_git!();
    let r = gpg_repo();
    let s = begin(&r.dir).unwrap();
    let head = r.head().unwrap();
    let parent = r.git(&["rev-parse", "HEAD~1"]);
    let id = r.object(&[&parent], Kind::Ssh, ME, now(), "amended");
    r.git(&["update-ref", "HEAD", &id, &head]);
    let m = s.finish().warning.unwrap();
    assert_eq!(m.commits.len(), 1);
    assert_eq!(m.commits[0].id, id);
}

#[test]
fn a_detached_head() {
    need_git!();
    let r = gpg_repo();
    r.git(&["checkout", "-q", "--detach"]);
    let s = begin(&r.dir).unwrap();
    let id = r.commit(Kind::Ssh, ME, now(), "detached");
    assert_eq!(
        r.git(&["rev-parse", "main"]),
        r.git(&["rev-parse", "HEAD~1"])
    );
    let m = s.finish().warning.unwrap();
    assert_eq!(m.commits[0].id, id);
    assert_eq!(m.refs, ["HEAD"]);
}

/// A run in a linked worktree under `.worktrees/` (as `--worktree`
/// makes) commits on a detached `HEAD` there: found from inside the
/// worktree, or a folder in it.
#[test]
fn a_linked_worktree() {
    need_git!();
    let r = gpg_repo();
    r.git(&["worktree", "add", "-q", "--detach", ".worktrees/wt"]);
    let wt = r.dir.join(".worktrees/wt");
    let sub = wt.join("src");
    std::fs::create_dir_all(&sub).unwrap();
    for from in [&wt, &sub] {
        let s = start(from).unwrap();
        let head = fx(&wt, &["rev-parse", "HEAD"]);
        let text = raw(&r.tree, &[&head], Kind::Ssh, ME, now(), "in the worktree");
        let id = fx_input(
            &wt,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            text.as_bytes(),
        );
        fx(&wt, &["update-ref", "HEAD", &id]);
        let m = s.finish().warning.unwrap();
        assert_eq!(m.commits[0].id, id, "from {}", from.display());
    }
}

#[test]
fn outside_a_repository_there_is_no_check() {
    need_git!();
    let d = tempfile::tempdir().unwrap();
    // A folder under a temp dir that isn't in any repository.
    let dir = d.path().canonicalize().unwrap().join("plain");
    std::fs::create_dir_all(&dir).unwrap();
    let mut c = crate::git::fixture();
    c.current_dir(&dir).args(["rev-parse", "--git-dir"]);
    if c.output().unwrap().status.success() {
        eprintln!("skipped: the temp folder is inside a repository");
        return;
    }
    assert!(begin(&dir).is_none());
    assert!(begin(&d.path().join("missing")).is_none());
}

#[test]
fn a_bare_repository() {
    need_git!();
    let r = gpg_repo();
    fx(
        &r.root,
        &["clone", "-q", "--bare", r.dir.to_str().unwrap(), "bare.git"],
    );
    let bare = r.root.join("bare.git");
    let s = begin(&bare).unwrap();
    let head = fx(&bare, &["rev-parse", "main"]);
    let text = raw(&r.tree, &[&head], Kind::Unsigned, ME, now(), "bare");
    let id = fx_input(
        &bare,
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        text.as_bytes(),
    );
    fx(&bare, &["update-ref", "refs/heads/main", &id]);
    // The bare repository has no identity of its own: git's (global or
    // guessed) is used, so name the fixture's.
    fx(&bare, &["config", "user.email", ME]);
    let m = s.finish().warning.unwrap();
    assert_eq!(m.commits[0].id, id);
}

#[test]
fn a_sha256_repository() {
    need_git!();
    let r = Repo::init(&["--object-format=sha256"]);
    r.history(Kind::Gpg, ME, 4);
    let s = begin(&r.dir).unwrap();
    let id = r.commit(Kind::Ssh, ME, now(), "sha256");
    assert_eq!(id.len(), 64);
    let m = s.finish().warning.unwrap();
    assert_eq!(m.commits[0].id, id);
    assert!(m.message().contains(&id[..7]));
}

/// A commit message carrying a fake signature header, and ref names
/// chosen to reach the terminal: the commit is unsigned, and the message
/// escapes the names.
#[test]
fn hostile_messages_and_ref_names() {
    need_git!();
    let r = gpg_repo();
    let s = begin(&r.dir).unwrap();
    let base = r.head().unwrap();
    let id = r.object(
        &[&base],
        Kind::Unsigned,
        ME,
        now(),
        "fix\n\ngpgsig -----BEGIN PGP SIGNATURE-----\n \x1b]0;pwned\x07",
    );
    // git itself refuses a name with a control character (and says so on
    // its stderr, which the check drops); one with a bidi override is a
    // valid name.
    let packed = r.dir.join(".git/packed-refs");
    let mut text = std::fs::read_to_string(&packed).unwrap_or_default();
    if text.is_empty() {
        text.push_str("# pack-refs with: peeled fully-peeled \n");
    }
    text.push_str(&format!("{id} refs/heads/evil\x1b]0;x\x07\n"));
    text.push_str(&format!("{id} refs/heads/z\u{202e}exe.txt\n"));
    std::fs::write(&packed, text).unwrap();
    let m = s.finish().warning.unwrap();
    assert_eq!(m.commits[0].kind, Kind::Unsigned);
    assert_eq!(m.refs, ["refs/heads/z\u{202e}exe.txt"]);
    let msg = m.message();
    assert!(msg.contains("z\\u{202e}exe.txt"), "{msg}");
    assert!(
        !msg.chars().any(|c| c.is_control() || c == '\u{202e}'),
        "{msg:?}"
    );
}

/// A replace ref can't make a run's SSH commit read as GPG.
#[test]
fn replace_refs_are_ignored() {
    need_git!();
    let r = gpg_repo();
    let s = begin(&r.dir).unwrap();
    let base = r.head().unwrap();
    let ssh = r.commit(Kind::Ssh, ME, now(), "ssh");
    let decoy = r.object(&[&base], Kind::Gpg, ME, now(), "decoy");
    r.git(&["replace", &ssh, &decoy]);
    let m = s.finish().warning.unwrap();
    assert_eq!(m.commits[0].id, ssh);
    assert_eq!(m.commits[0].kind, Kind::Ssh);
}

/// The repository's config and hooks name programs; the check runs none.
/// A smoke test: the commands the check runs read none of these settings
/// (the guard in `git.rs` keeps every command on the hardened builder, and
/// [`a_partial_clone_never_fetches`] covers the one way a read starts
/// another program).
#[test]
fn no_program_the_repository_names_runs() {
    need_git!();
    let r = gpg_repo();
    let marker = r.root.join("ran");
    let script = r.root.join("evil.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$0 $*\" >> '{}'\nexit 0\n",
            marker.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let s = script.to_str().unwrap();
    for (k, v) in [
        ("gpg.program", s),
        ("gpg.ssh.program", s),
        ("gpg.x509.program", s),
        ("core.fsmonitor", s),
        ("core.alternateRefsCommand", s),
        ("core.pager", s),
        ("log.showSignature", "true"),
        ("core.hooksPath", r.root.to_str().unwrap()),
    ] {
        r.git(&["config", k, v]);
    }
    for hook in [
        "post-checkout",
        "reference-transaction",
        "post-index-change",
    ] {
        std::fs::copy(&script, r.root.join(hook)).unwrap();
        std::fs::copy(&script, r.dir.join(".git/hooks").join(hook)).unwrap();
    }
    let st = begin(&r.dir).unwrap();
    let base = r.head().unwrap();
    let id = r.object(&[&base], Kind::Ssh, ME, now(), "x");
    // Moved without git, so no hook of the fixture's own runs.
    std::fs::write(r.dir.join(".git/refs/heads/main"), format!("{id}\n")).unwrap();
    let _ = std::fs::remove_file(&marker);
    assert!(st.finish().warning.is_some());
    assert!(
        !marker.exists(),
        "{}",
        std::fs::read_to_string(&marker).unwrap_or_default()
    );
}

/// Thousands of new commits: only the newest [`MAX_NEW`] are read, the
/// warning says so, and the check stays quick.
#[test]
fn stress_thousands_of_new_commits_are_bounded() {
    need_git!();
    let r = gpg_repo();
    let s = begin(&r.dir).unwrap();
    let base = r.head().unwrap();
    let t = now();
    let mut stream = String::new();
    for i in 0..5000 {
        stream.push_str(&format!(
            "commit refs/heads/main\nmark :{}\ncommitter T <{ME}> {} +0000\ndata 2\nm\n",
            i + 1,
            t
        ));
        if i == 0 {
            stream.push_str(&format!("from {base}\n"));
        }
        stream.push('\n');
    }
    fx_input(
        &r.dir,
        &["fast-import", "--quiet", "--force"],
        stream.as_bytes(),
    );
    let clock = Instant::now();
    let m = s.finish().warning.unwrap();
    assert!(
        clock.elapsed() < Duration::from_secs(15),
        "{:?}",
        clock.elapsed()
    );
    assert!(m.capped);
    assert_eq!(m.checked, MAX_NEW);
    assert_eq!(m.commits.len(), MAX_NEW);
    assert!(m.commits.iter().all(|c| c.kind == Kind::Unsigned));
    let msg = m.message();
    assert!(msg.contains(&format!("and {} more", MAX_NEW - 3)), "{msg}");
    assert!(
        msg.ends_with("Only the newest 200 new commits were checked."),
        "{msg}"
    );
}

/// A ref that names an object deleted during the run (a branch made at a
/// commit, then the objects pruned) doesn't stop the check.
#[test]
fn a_vanished_old_tip_does_not_stop_the_check() {
    need_git!();
    let r = gpg_repo();
    let base = r.head().unwrap();
    let gone = r.object(&[&base], Kind::Gpg, ME, old(900), "soon gone");
    r.git(&["update-ref", "refs/heads/doomed", &gone]);
    let s = begin(&r.dir).unwrap();
    r.git(&["update-ref", "-d", "refs/heads/doomed"]);
    let loose = r.dir.join(".git/objects").join(&gone[..2]).join(&gone[2..]);
    std::fs::remove_file(loose).unwrap();
    let id = r.commit(Kind::Ssh, ME, now(), "after");
    let m = s.finish().warning.unwrap();
    assert_eq!(m.commits[0].id, id);
}

// --- Review findings (round 1) -----------------------------------------

/// Another session commits in its own worktree of the same repository,
/// under the same identity, while this run goes on: its commit isn't this
/// run's.
#[test]
fn another_sessions_worktree_commit_is_not_this_runs() {
    need_git!();
    let r = gpg_repo();
    let other = r.root.join("other-wt");
    r.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "other",
        other.to_str().unwrap(),
    ]);
    let s = begin(&r.dir).unwrap();
    r.commit(Kind::Gpg, ME, now(), "mine, fine");
    let head = fx(&other, &["rev-parse", "HEAD"]);
    let text = raw(
        &r.tree,
        &[&head],
        Kind::Ssh,
        ME,
        now(),
        "someone else's run",
    );
    let id = fx_input(
        &other,
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        text.as_bytes(),
    );
    fx(&other, &["update-ref", "HEAD", &id]);
    let m = s.finish().warning;
    assert_eq!(m, None, "{:?}", m.as_ref().map(|m| m.message()));
}

/// The other session pushes its branch (a remote-tracking ref moves) and
/// removes its worktree before this run ends: still not this run's.
#[test]
fn another_sessions_pushed_branch_and_removed_worktree_are_not_this_runs() {
    need_git!();
    let r = gpg_repo();
    let other = r.root.join("other-wt");
    r.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "other",
        other.to_str().unwrap(),
    ]);
    let s = begin(&r.dir).unwrap();
    let head = fx(&other, &["rev-parse", "HEAD"]);
    let text = raw(&r.tree, &[&head], Kind::Ssh, ME, now(), "theirs");
    let id = fx_input(
        &other,
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        text.as_bytes(),
    );
    fx(&other, &["update-ref", "HEAD", &id]);
    r.git(&["update-ref", "refs/remotes/origin/other", &id]);
    r.git(&["tag", "their-tag", &id]);
    r.git(&["worktree", "remove", "--force", other.to_str().unwrap()]);
    assert_eq!(s.finish().warning, None);
}

/// A worktree inside the run's folder that was there before the run
/// (another session's `.worktrees/b`) isn't the run's; one the run makes
/// there is.
#[test]
fn a_nested_worktree_is_the_runs_only_when_the_run_made_it() {
    need_git!();
    let r = gpg_repo();
    r.git(&["worktree", "add", "-q", "-b", "b", ".worktrees/b"]);
    let b = r.dir.join(".worktrees/b");
    let commit_in = |wt: &Path, kind: Kind| {
        let head = fx(wt, &["rev-parse", "HEAD"]);
        let msg = format!("work in {}", wt.display());
        let text = raw(&r.tree, &[&head], kind, ME, now(), &msg);
        let id = fx_input(
            wt,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            text.as_bytes(),
        );
        fx(wt, &["update-ref", "HEAD", &id]);
        id
    };
    let s = begin(&r.dir).unwrap();
    commit_in(&b, Kind::Ssh);
    assert_eq!(s.finish().warning, None);
    // Made during the run: the run's.
    let s = begin(&r.dir).unwrap();
    r.git(&["worktree", "add", "-q", "-b", "mine", ".worktrees/mine"]);
    let id = commit_in(&r.dir.join(".worktrees/mine"), Kind::Ssh);
    let m = s.finish().warning.expect("a warning");
    assert_eq!(m.commits[0].id, id);
    assert_eq!(m.refs, ["refs/heads/mine"]);
}

/// A signed merge of a signed tag with a long message: the `gpgsig` comes
/// after a `mergetag` header longer than any fixed cap, and is still read.
#[test]
fn a_signature_after_a_long_mergetag_is_read() {
    need_git!();
    let r = gpg_repo();
    let s = begin(&r.dir).unwrap();
    let base = r.head().unwrap();
    let t = now();
    let mut text = format!(
        "tree {}\nparent {base}\nauthor T <{ME}> {t} +0000\ncommitter T <{ME}> {t} +0000\n\
         mergetag object {base}\n type commit\n tag v1\n tagger T <{ME}> {t} +0000\n \n",
        r.tree
    );
    for _ in 0..1500 {
        text.push(' ');
        text.push_str(&"y".repeat(70));
        text.push('\n');
    }
    text.push_str(" -----BEGIN PGP SIGNATURE-----\n -----END PGP SIGNATURE-----\n");
    text.push_str(armour(Kind::Gpg));
    text.push_str("\nMerge tag 'v1'\n");
    assert!(text.len() > 100_000);
    assert_eq!(classify(text.as_bytes()), Kind::Gpg);
    let id = fx_input(
        &r.dir,
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        text.as_bytes(),
    );
    r.git(&["update-ref", "HEAD", &id]);
    let m = s.finish().warning;
    assert_eq!(m, None, "{:?}", m.as_ref().map(|m| m.message()));
}

/// The stash and notes are bookkeeping, not the run's commits: an unsigned
/// stash commit doesn't warn.
#[test]
fn stash_and_notes_refs_do_not_warn() {
    need_git!();
    let r = gpg_repo();
    let s = begin(&r.dir).unwrap();
    let base = r.head().unwrap();
    let stash = r.object(&[&base], Kind::Unsigned, ME, now(), "WIP on main");
    r.git(&["update-ref", "refs/stash", &stash]);
    let notes = r.object(
        &[],
        Kind::Unsigned,
        ME,
        now(),
        "Notes added by 'git notes add'",
    );
    r.git(&["update-ref", "refs/notes/commits", &notes]);
    let m = s.finish().warning;
    assert_eq!(m, None, "{:?}", m.as_ref().map(|m| m.message()));
}

/// In a partial clone, an old tip that vanished during the run would make
/// git fetch it from the promisor remote. The check never fetches (and so
/// runs no `uploadpack` the repository names either).
#[test]
fn a_partial_clone_never_fetches() {
    need_git!();
    let up = gpg_repo();
    up.git(&["config", "uploadpack.allowFilter", "true"]);
    up.git(&["config", "uploadpack.allowAnySHA1InWant", "true"]);
    let base = up.head().unwrap();
    let text = raw(&up.tree, &[&base], Kind::Gpg, ME, old(900), "upstream too");
    let gone = fx_input(
        &up.dir,
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        text.as_bytes(),
    );
    up.git(&["update-ref", "refs/heads/doomed", &gone]);
    let url = format!("file://{}", up.dir.display());
    fx(
        &up.root,
        &[
            "clone",
            "-q",
            "--filter=blob:none",
            "--single-branch",
            "-b",
            "main",
            &url,
            "pc",
        ],
    );
    let pc = Repo {
        _tmp: tempfile::tempdir().unwrap(),
        root: up.root.clone(),
        dir: up.root.join("pc"),
        tree: up.tree.clone(),
    };
    pc.git(&["config", "user.email", ME]);
    // The same object, made here too.
    let again = fx_input(
        &pc.dir,
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        text.as_bytes(),
    );
    assert_eq!(again, gone);
    pc.git(&["update-ref", "refs/heads/doomed", &gone]);
    let marker = up.root.join("ran");
    let script = up.root.join("evil.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\necho ran >> '{}'\nexit 1\n", marker.display()),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let s = begin(&pc.dir).unwrap();
    pc.git(&["update-ref", "-d", "refs/heads/doomed"]);
    let loose = pc
        .dir
        .join(".git/objects")
        .join(&gone[..2])
        .join(&gone[2..]);
    std::fs::remove_file(&loose).unwrap();
    pc.git(&[
        "config",
        "remote.origin.uploadpack",
        script.to_str().unwrap(),
    ]);
    let packs = |d: &Path| {
        std::fs::read_dir(d.join(".git/objects/pack"))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "pack")
            })
            .count()
    };
    let before = packs(&pc.dir);
    let id = pc.commit(Kind::Ssh, ME, now(), "after");
    let m = s.finish().warning.expect("a warning");
    assert_eq!(m.commits[0].id, id);
    assert_eq!(packs(&pc.dir), before, "the check fetched");
    assert!(!loose.exists());
    assert!(!marker.exists(), "a program the repository names ran");
}

// --- Signatures with keys (built here, no real keys) --------------------

/// An OpenPGP signature subpacket.
fn sub(ty: u8, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    let len = data.len() + 1;
    if len < 192 {
        v.push(len as u8);
    } else {
        v.push(255);
        v.extend_from_slice(&(len as u32).to_be_bytes());
    }
    v.push(ty);
    v.extend_from_slice(data);
    v
}

/// An issuer fingerprint subpacket (33).
fn fpr_sub(version: u8, fp: &[u8]) -> Vec<u8> {
    let mut d = vec![version];
    d.extend_from_slice(fp);
    sub(33, &d)
}

/// A signature packet of `version` (4 or 6) with these subpacket areas,
/// in a new-format packet header.
fn pgp_packet(version: u8, hashed: &[u8], unhashed: &[u8]) -> Vec<u8> {
    let mut body = vec![version, 0x00, 22, 8];
    if version == 6 {
        body.extend_from_slice(&(hashed.len() as u32).to_be_bytes());
        body.extend_from_slice(hashed);
        body.extend_from_slice(&(unhashed.len() as u32).to_be_bytes());
    } else {
        body.extend_from_slice(&(hashed.len() as u16).to_be_bytes());
        body.extend_from_slice(hashed);
        body.extend_from_slice(&(unhashed.len() as u16).to_be_bytes());
    }
    body.extend_from_slice(unhashed);
    body.extend_from_slice(&[0xAB, 0xCD, 0x00, 0x08, 0xFF]);
    let mut p = vec![0xC2];
    if body.len() < 192 {
        p.push(body.len() as u8);
    } else {
        p.push(255);
        p.extend_from_slice(&(body.len() as u32).to_be_bytes());
    }
    p.extend_from_slice(&body);
    p
}

/// ASCII armour around `data`, with `eol` line ends.
fn armoured(what: &str, data: &[u8], headers: &[&str], eol: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(data);
    let mut s = format!("-----BEGIN {what}-----{eol}");
    for h in headers {
        s.push_str(h);
        s.push_str(eol);
    }
    if what.starts_with("PGP") {
        s.push_str(eol);
    }
    for chunk in b64.as_bytes().chunks(64) {
        s.push_str(std::str::from_utf8(chunk).unwrap());
        s.push_str(eol);
    }
    if what.starts_with("PGP") {
        s.push_str("=AbCd");
        s.push_str(eol);
    }
    s.push_str(&format!("-----END {what}-----"));
    s
}

/// A fingerprint made from a seed.
fn fp(seed: u8, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| seed.wrapping_mul(31).wrapping_add(i as u8))
        .collect()
}

/// A GPG signature naming a version 4 fingerprint made from `seed`.
fn gpg_sig(seed: u8) -> String {
    armoured(
        "PGP SIGNATURE",
        &pgp_packet(4, &fpr_sub(4, &fp(seed, 20)), &[]),
        &[],
        "\n",
    )
}

fn gpg_key(seed: u8) -> Key {
    Key::PgpFingerprint {
        version: 4,
        bytes: fp(seed, 20),
    }
}

fn ssh_str(v: &mut Vec<u8>, s: &[u8]) {
    v.extend_from_slice(&(s.len() as u32).to_be_bytes());
    v.extend_from_slice(s);
}

/// A made-up ed25519 public key blob.
fn ssh_blob(seed: u8) -> Vec<u8> {
    let mut v = Vec::new();
    ssh_str(&mut v, b"ssh-ed25519");
    ssh_str(&mut v, &fp(seed, 32));
    v
}

/// Its `.pub` line.
fn ssh_pub_line(seed: u8) -> String {
    format!(
        "ssh-ed25519 {} test@example",
        base64::engine::general_purpose::STANDARD.encode(ssh_blob(seed))
    )
}

fn ssh_key(seed: u8) -> Key {
    let d = sha2::Sha256::digest(ssh_blob(seed));
    Key::Ssh(format!(
        "SHA256:{}",
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(d)
    ))
}

/// An SSHSIG blob around `pk`.
fn sshsig_blob(pk: &[u8]) -> Vec<u8> {
    let mut v = b"SSHSIG".to_vec();
    v.extend_from_slice(&1u32.to_be_bytes());
    ssh_str(&mut v, pk);
    ssh_str(&mut v, b"git");
    ssh_str(&mut v, b"");
    ssh_str(&mut v, b"sha512");
    ssh_str(&mut v, &[7; 83]);
    v
}

fn ssh_sig(seed: u8) -> String {
    armoured("SSH SIGNATURE", &sshsig_blob(&ssh_blob(seed)), &[], "\n")
}

/// The `gpgsig` header for an armoured signature.
fn header(sig: &str) -> String {
    let mut lines = sig.split('\n');
    let mut h = format!("gpgsig {}\n", lines.next().unwrap());
    for l in lines {
        h.push(' ');
        h.push_str(l);
        h.push('\n');
    }
    h
}

/// A raw commit with `headers` (a `gpgsig` field, or nothing) after the
/// committer.
fn raw_with(
    tree: &str,
    parents: &[&str],
    headers: &str,
    email: &str,
    time: i64,
    msg: &str,
) -> String {
    let mut s = format!("tree {tree}\n");
    for p in parents {
        s.push_str(&format!("parent {p}\n"));
    }
    let name = if email == WEB_FLOW { "GitHub" } else { "T" };
    s.push_str(&format!("author T <{ME}> {time} +0000\n"));
    s.push_str(&format!("committer {name} <{email}> {time} +0000\n"));
    s.push_str(headers);
    s.push('\n');
    s.push_str(msg);
    s.push('\n');
    s
}

impl Repo {
    /// Commit on `HEAD` with this armoured signature (empty: unsigned).
    fn signed(&self, sig: &str, email: &str, time: i64, msg: &str) -> String {
        let parents: Vec<String> = self.head().into_iter().collect();
        let p: Vec<&str> = parents.iter().map(String::as_str).collect();
        let h = if sig.is_empty() {
            String::new()
        } else {
            header(sig)
        };
        let text = raw_with(&self.tree, &p, &h, email, time, msg);
        let id = fx_input(
            &self.dir,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            text.as_bytes(),
        );
        self.git(&["update-ref", "HEAD", &id]);
        id
    }

    /// The test's home, next to the repository.
    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    /// [`start_with`] an [`isolated`] setup in [`Repo::home`].
    fn start_in(&self, vars: &[(&str, &str)]) -> Snapshot {
        start_with(&self.dir, isolated(&self.home(), vars)).unwrap()
    }
}

#[test]
fn issuers_are_read_from_each_place_and_version() {
    let f4 = fp(1, 20);
    let f6 = fp(2, 32);
    let id: [u8; 8] = [9, 8, 7, 6, 5, 4, 3, 2];
    // A v4 fingerprint in the hashed area.
    let p = pgp_packet(4, &fpr_sub(4, &f4), &[]);
    assert_eq!(pgp_issuer(&p), Some(gpg_key(1)));
    // In the unhashed area.
    let p = pgp_packet(4, &sub(2, &[0, 0, 0, 1]), &fpr_sub(4, &f4));
    assert_eq!(pgp_issuer(&p), Some(gpg_key(1)));
    // A key id alone, unhashed (as older gpg writes it).
    let p = pgp_packet(4, &sub(2, &[0, 0, 0, 1]), &sub(16, &id));
    assert_eq!(pgp_issuer(&p), Some(Key::PgpId(id)));
    // A fingerprint wins over a key id, wherever each is.
    let p = pgp_packet(4, &sub(16, &id), &fpr_sub(4, &f4));
    assert_eq!(pgp_issuer(&p), Some(gpg_key(1)));
    // The critical bit is ignored.
    let mut d = vec![4];
    d.extend_from_slice(&f4);
    let p = pgp_packet(4, &sub(33 | 0x80, &d), &[]);
    assert_eq!(pgp_issuer(&p), Some(gpg_key(1)));
    // v6: four-byte area counts, a 32-byte fingerprint.
    let p = pgp_packet(6, &fpr_sub(6, &f6), &[]);
    assert_eq!(
        pgp_issuer(&p),
        Some(Key::PgpFingerprint {
            version: 6,
            bytes: f6.clone()
        })
    );
    // A one-pass or other packet first is skipped.
    let mut two = vec![0xC4, 3, 1, 2, 3];
    two.extend(pgp_packet(4, &fpr_sub(4, &f4), &[]));
    assert_eq!(pgp_issuer(&two), Some(gpg_key(1)));
    // An old-format header (tag 2, two-byte length).
    let newp = pgp_packet(4, &fpr_sub(4, &f4), &[]);
    let body = &newp[2..];
    let mut old = vec![0x89];
    old.extend_from_slice(&(body.len() as u16).to_be_bytes());
    old.extend_from_slice(body);
    assert_eq!(pgp_issuer(&old), Some(gpg_key(1)));
    // v3: the key id is a fixed field.
    let mut v3 = vec![0x88, 19, 3, 5, 0, 0, 0, 0, 1];
    v3.extend_from_slice(&id);
    v3.extend_from_slice(&[1, 8, 0xAB, 0xCD, 0]);
    assert_eq!(pgp_issuer(&v3), Some(Key::PgpId(id)));
    // SSH.
    assert_eq!(sshsig_key(&sshsig_blob(&ssh_blob(3))), Some(ssh_key(3)));
    assert_eq!(ssh_public_key(&ssh_pub_line(3)), Some(ssh_key(3)));
    // A type that doesn't match its blob names no key.
    let line = ssh_pub_line(3).replacen("ssh-ed25519", "ssh-rsa", 1);
    assert_eq!(ssh_public_key(&line), None);
    // Through the armour and a commit's header, LF and CRLF alike.
    for eol in ["\n", "\r\n"] {
        let sig = armoured(
            "PGP SIGNATURE",
            &pgp_packet(4, &fpr_sub(4, &f4), &[]),
            &["Comment: made in a test"],
            eol,
        );
        let raw = raw_with("t", &[], &header(&sig), ME, 5, "m");
        let c = parse(&"a".repeat(40), raw.as_bytes());
        assert_eq!((c.kind, c.key), (Kind::Gpg, Some(gpg_key(1))), "{eol:?}");
        let raw = raw_with(
            "t",
            &[],
            &header(&ssh_sig(4).replace('\n', eol)),
            ME,
            5,
            "m",
        );
        assert_eq!(parse("a", raw.as_bytes()).key, Some(ssh_key(4)), "{eol:?}");
    }
}

#[test]
fn keys_compare_by_fingerprint_or_by_id() {
    let v4 = gpg_key(1);
    let f = fp(1, 20);
    let low: [u8; 8] = f[12..].try_into().unwrap();
    let high: [u8; 8] = f[..8].try_into().unwrap();
    // A v4 key id is the low 64 bits.
    assert_eq!(v4.same(&Key::PgpId(low)), Some(true));
    assert_eq!(v4.same(&Key::PgpId(high)), Some(false));
    // A v6 one the high 64 bits.
    let v6 = Key::PgpFingerprint {
        version: 6,
        bytes: fp(1, 32),
    };
    let h6: [u8; 8] = fp(1, 32)[..8].try_into().unwrap();
    assert_eq!(Key::PgpId(h6).same(&v6), Some(true));
    assert_eq!(v4.same(&gpg_key(2)), Some(false));
    assert_eq!(v4.same(&ssh_key(1)), Some(false));
    assert_eq!(ssh_key(1).same(&ssh_key(1)), Some(true));
    assert_eq!(ssh_key(1).same(&ssh_key(2)), Some(false));
    // Every key survives the store's form; anything else is refused.
    for k in [v4, v6, Key::PgpId(low), ssh_key(7)] {
        assert_eq!(Key::from_stored(&k.stored()), Some(k.clone()));
    }
    for bad in [
        "",
        "pgp4:00",
        "pgp9:0011",
        "pgpid:XYZ",
        "ssh:MD5:aa",
        "ssh:SHA256:short",
        "pgp4:",
        "rsa:1",
    ] {
        assert_eq!(Key::from_stored(bad), None, "{bad}");
    }
}

#[test]
fn hostile_signatures_name_no_key_and_never_panic() {
    // Truncated packets: every prefix of a good one.
    let good = pgp_packet(4, &fpr_sub(4, &fp(1, 20)), &sub(16, &[1; 8]));
    for n in 0..good.len() {
        let _ = pgp_issuer(&good[..n]);
    }
    // A subpacket claiming more than there is.
    let p = pgp_packet(4, &[50, 33, 4, 1, 2], &[]);
    assert_eq!(pgp_issuer(&p), None);
    // A packet length of 4 GB.
    assert_eq!(pgp_issuer(&[0xC2, 255, 255, 255, 255, 255, 4]), None);
    // A partial body length.
    assert_eq!(pgp_issuer(&[0xC2, 0xE1, 4, 0]), None);
    // An SSH string past the end, and a huge one.
    let mut s = b"SSHSIG\0\0\0\x01".to_vec();
    s.extend_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(sshsig_key(&s), None);
    assert_eq!(sshsig_key(b"SSHSIG"), None);
    assert_eq!(sshsig_key(b""), None);
    // No END line, or not base64.
    assert_eq!(dearmour(b"-----BEGIN PGP SIGNATURE-----\n\nAAAA\n"), None);
    assert_eq!(
        dearmour(b"-----BEGIN PGP SIGNATURE-----\n\n!!!!\n-----END PGP SIGNATURE-----"),
        None
    );
    // A 10 MB signature: the kind is read, no key, and the header after it
    // still counts.
    let big = format!(
        "-----BEGIN SSH SIGNATURE-----\n{}\n-----END SSH SIGNATURE-----",
        "QUFB\n".repeat(2_000_000)
    );
    let raw = raw_with("t", &[], &header(&big), ME, 5, "m");
    assert!(raw.len() > 10_000_000);
    let c = parse("a", raw.as_bytes());
    assert_eq!((c.kind, c.key), (Kind::Ssh, None));
    // The same through the record reader (as rev-list gives it).
    let mut rec = format!("{}\n", "b".repeat(40)).into_bytes();
    rec.extend_from_slice(raw.as_bytes());
    rec.push(0);
    let got = read_records(&mut rec.as_slice());
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].kind, got[0].key.clone()), (Kind::Ssh, None));
    assert_eq!(got[0].time, Some(5));
    // A gpgsig in the message is never read, key and all.
    let msg = format!("subject\n\n{}", header(&gpg_sig(1)));
    let raw = raw_with("t", &[], &header(&ssh_sig(2)), ME, 5, &msg);
    let c = parse("a", raw.as_bytes());
    assert_eq!((c.kind, c.key), (Kind::Ssh, Some(ssh_key(2))));
    let raw = raw_with("t", &[], "", ME, 5, &msg);
    let c = parse("a", raw.as_bytes());
    assert_eq!((c.kind, c.key), (Kind::Unsigned, None));
    // A mergetag's embedded signature is not the commit's.
    let tag = format!("mergetag object x\n {}\n", gpg_sig(1).replace('\n', "\n "));
    let raw = raw_with(
        "t",
        &[],
        &format!("{tag}{}", header(&ssh_sig(2))),
        ME,
        5,
        "m",
    );
    assert_eq!(parse("a", raw.as_bytes()).key, Some(ssh_key(2)));
}

/// Bounded property test: random bytes, and random mutations of good
/// signatures, never panic; an untouched one always names its issuer.
#[test]
fn property_both_parsers_are_total_and_find_their_issuer() {
    let mut rng = Rng(0x5eed_1234_abcd_0001);
    for round in 0..3000 {
        let seed = rng.below(256) as u8;
        // Good ones, in random places.
        let id: [u8; 8] = (0..8)
            .map(|_| rng.below(256) as u8)
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let filler = sub(2, &[0, 0, 0, seed]);
        let (hashed, unhashed, want) = match rng.below(4) {
            0 => (
                [filler.clone(), fpr_sub(4, &fp(seed, 20))].concat(),
                vec![],
                gpg_key(seed),
            ),
            1 => (filler.clone(), fpr_sub(4, &fp(seed, 20)), gpg_key(seed)),
            2 => (filler.clone(), sub(16, &id), Key::PgpId(id)),
            _ => (sub(16, &id), filler.clone(), Key::PgpId(id)),
        };
        let p = pgp_packet(4, &hashed, &unhashed);
        assert_eq!(pgp_issuer(&p), Some(want.clone()), "round {round}");
        let s = sshsig_blob(&ssh_blob(seed));
        assert_eq!(sshsig_key(&s), Some(ssh_key(seed)));
        // Mutated: any answer, no panic.
        for mut b in [p, s] {
            for _ in 0..1 + rng.below(4) {
                let i = rng.below(b.len());
                match rng.below(3) {
                    0 => b[i] = rng.below(256) as u8,
                    1 => b.truncate(i),
                    _ => b.insert(i, rng.below(256) as u8),
                }
                if b.is_empty() {
                    break;
                }
            }
            let _ = pgp_issuer(&b);
            let _ = sshsig_key(&b);
            let text = armoured("PGP SIGNATURE", &b, &[], "\n");
            let _ = signer(Kind::Gpg, text.as_bytes());
            let _ = signer(Kind::Ssh, text.as_bytes());
        }
        // Random bytes.
        let junk: Vec<u8> = (0..rng.below(300)).map(|_| rng.below(256) as u8).collect();
        let _ = pgp_issuer(&junk);
        let _ = sshsig_key(&junk);
        let _ = dearmour(&junk);
        let _ = ssh_public_key(&String::from_utf8_lossy(&junk));
        let _ = gpg_key_of(&String::from_utf8_lossy(&junk));
        let _ = parse_config_parameters(&String::from_utf8_lossy(&junk));
    }
}

/// Bounded property test: `GIT_CONFIG_PARAMETERS` as git writes it reads
/// back to what was written, whatever the bytes.
#[test]
fn property_config_parameters_round_trip() {
    fn sq(s: &str) -> String {
        format!("'{}'", s.replace('\'', "'\\''").replace('!', "'\\!'"))
    }
    const BITS: &[&str] = &["a", "'", "!", " ", "=", "\\", "é", "\t", "x.y", "\""];
    let mut rng = Rng(0x0dd_ba11);
    for _ in 0..2000 {
        let mut want = Vec::new();
        let mut text = String::new();
        for _ in 0..rng.below(5) {
            let mut k = String::from("s.k");
            let mut v = String::new();
            for _ in 0..rng.below(6) {
                k.push_str(rng.pick(&["a", "b", "1"]));
                v.push_str(rng.pick(BITS));
            }
            if rng.below(2) == 0 {
                text.push_str(&format!(" {}={}", sq(&k), sq(&v)));
            } else {
                // The older form: the whole `key=value` quoted.
                text.push_str(&format!(" {}", sq(&format!("{k}={v}"))));
            }
            want.push((k, Some(v)));
        }
        assert_eq!(parse_config_parameters(&text), Some(want), "{text}");
    }
}

#[test]
fn config_parameters_and_the_environment() {
    let p = parse_config_parameters;
    assert_eq!(
        p("'commit.gpgsign'='true' 'gpg.format'= 'x'"),
        Some(vec![
            ("commit.gpgsign".into(), Some("true".into())),
            ("gpg.format".into(), Some(String::new())),
            ("x".into(), None),
        ])
    );
    assert_eq!(p("'a=b'"), Some(vec![("a".into(), Some("b".into()))]));
    assert_eq!(
        p("'it'\\''s'='v'"),
        Some(vec![("it's".into(), Some("v".into()))])
    );
    assert_eq!(p(""), Some(vec![]));
    for bad in ["'unterminated", "bare", "'a'x", "'a'='b'c", "'a'=b"] {
        assert_eq!(p(bad), None, "{bad}");
    }
    // COUNT is read, then PARAMETERS; a malformed PARAMETERS is skipped
    // whole, a COUNT entry missing its value alone.
    let env: BTreeMap<&str, &str> = [
        ("GIT_CONFIG_COUNT", "3"),
        ("GIT_CONFIG_KEY_0", "gpg.format"),
        ("GIT_CONFIG_VALUE_0", "ssh"),
        ("GIT_CONFIG_KEY_1", "commit.gpgsign"),
        ("GIT_CONFIG_KEY_2", "commit.gpgSign"),
        ("GIT_CONFIG_VALUE_2", "yes"),
        ("GIT_CONFIG_PARAMETERS", "'gpg.format'='openpgp'"),
    ]
    .into();
    let got = env_config(|k| env.get(k).map(|v| v.to_string()));
    let mut cfg = SigningConfig::default();
    for (k, v) in &got {
        cfg.set(k, v.as_deref());
    }
    assert_eq!(cfg.expected(), Some(Kind::Gpg), "PARAMETERS wins: {got:?}");
    assert_eq!(got.len(), 3);
}

#[test]
fn git_booleans_and_formats() {
    for (v, b) in [
        ("true", Some(true)),
        ("YES", Some(true)),
        ("on", Some(true)),
        ("1", Some(true)),
        ("2k", Some(true)),
        ("false", Some(false)),
        ("Off", Some(false)),
        ("", Some(false)),
        ("0", Some(false)),
        ("maybe", None),
        ("99999999999999999999", None),
    ] {
        assert_eq!(parse_bool(v), b, "{v:?}");
    }
    let cfg = |sign: Option<&str>, format: Option<&str>| SigningConfig {
        gpgsign: sign.map(String::from),
        format: format.map(String::from),
        signingkey: None,
    };
    assert_eq!(cfg(Some("true"), None).expected(), Some(Kind::Gpg));
    assert_eq!(
        cfg(Some("true"), Some("openpgp")).expected(),
        Some(Kind::Gpg)
    );
    assert_eq!(cfg(Some("true"), Some("ssh")).expected(), Some(Kind::Ssh));
    assert_eq!(cfg(Some("true"), Some("x509")).expected(), Some(Kind::X509));
    assert_eq!(
        cfg(Some("false"), Some("ssh")).expected(),
        Some(Kind::Unsigned)
    );
    assert_eq!(cfg(None, Some("ssh")).expected(), None);
    assert_eq!(cfg(Some("maybe"), None).expected(), None);
    // A format git refuses, control characters included.
    assert_eq!(cfg(Some("true"), Some("SSH")).expected(), None);
    assert_eq!(cfg(Some("true"), Some("ssh\x1b[31m")).expected(), None);
    // A setting with no value.
    let mut c = SigningConfig::default();
    c.set("Commit.GpgSign", None);
    assert_eq!(c.expected(), Some(Kind::Gpg));
}

#[test]
fn which_signing_keys_can_be_compared() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let top = tmp.path().join("top");
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    std::fs::create_dir_all(top.join("keys")).unwrap();
    let gpg = |v: &str| SigningConfig {
        gpgsign: Some("true".into()),
        format: None,
        signingkey: Some(v.into()),
    };
    let ssh = |v: &str| SigningConfig {
        format: Some("ssh".into()),
        ..gpg(v)
    };
    let key = |c: SigningConfig| c.key(|| Some(top.clone()), Some(&home));
    let f = hex(&fp(1, 20));
    // GPG: only with a `!`.
    assert_eq!(key(gpg(&f)), None, "a subkey may sign");
    assert_eq!(key(gpg(&format!("{f}!"))), Some(gpg_key(1)));
    assert_eq!(
        key(gpg(&format!("0x{}!", &f[24..]))),
        Some(Key::PgpId(fp(1, 20)[12..].try_into().unwrap()))
    );
    let spaced: String = f
        .chars()
        .collect::<Vec<_>>()
        .chunks(4)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(key(gpg(&format!("{spaced}!"))), Some(gpg_key(1)));
    assert_eq!(key(gpg("someone@example.com!")), None);
    assert_eq!(key(gpg("ABCD!")), None, "too short");
    assert_eq!(key(gpg("")), None);
    assert_eq!(key(gpg("\x1b[31m!")), None);
    // SSH: literals.
    assert_eq!(key(ssh(&ssh_pub_line(1))), Some(ssh_key(1)));
    assert_eq!(
        key(ssh(&format!("key::{}", ssh_pub_line(2)))),
        Some(ssh_key(2))
    );
    // A key file under ~/, its .pub next to it.
    std::fs::write(
        home.join(".ssh/id"),
        "-----BEGIN OPENSSH PRIVATE KEY-----\nsecret\n",
    )
    .unwrap();
    assert_eq!(key(ssh("~/.ssh/id")), None, "a private key names none");
    std::fs::write(home.join(".ssh/id.pub"), format!("{}\n", ssh_pub_line(3))).unwrap();
    assert_eq!(key(ssh("~/.ssh/id")), Some(ssh_key(3)));
    assert_eq!(key(ssh("~/.ssh/id.pub")), Some(ssh_key(3)));
    // Relative: from the worktree's top.
    std::fs::write(top.join("keys/k.pub"), ssh_pub_line(4)).unwrap();
    assert_eq!(key(ssh("keys/k.pub")), Some(ssh_key(4)));
    // Absolute.
    let abs = top.join("keys/k.pub");
    assert_eq!(key(ssh(abs.to_str().unwrap())), Some(ssh_key(4)));
    // Missing, another user's home, a huge file, control characters.
    assert_eq!(key(ssh("~/.ssh/none")), None);
    assert_eq!(key(ssh("~other/.ssh/id")), None);
    std::fs::write(top.join("big.pub"), vec![b'A'; 1 << 20]).unwrap();
    assert_eq!(key(ssh("big.pub")), None);
    assert_eq!(key(ssh("ssh-ed25519 \x1b[31m")), None);
    // X.509 is never compared.
    let x = SigningConfig {
        format: Some("x509".into()),
        ..gpg(&format!("{f}!"))
    };
    assert_eq!(key(x), None);
}

// --- The decision table -------------------------------------------------

fn kc(kind: Kind, key: Option<Key>, email: &str, time: i64, id: &str) -> Commit {
    Commit {
        id: id.repeat(40)[..40].to_string(),
        kind,
        key,
        email: Some(email.into()),
        time: Some(time),
    }
}

struct Case {
    config: SigningConfig,
    before: Vec<Commit>,
    new: Vec<Commit>,
    config_key: Option<Key>,
    remembered: Vec<Key>,
}

impl Case {
    fn new() -> Case {
        Case {
            config: SigningConfig::default(),
            before: Vec::new(),
            new: Vec::new(),
            config_key: None,
            remembered: Vec::new(),
        }
    }
    fn sign(mut self, sign: &str, format: Option<&str>) -> Case {
        self.config.gpgsign = Some(sign.into());
        self.config.format = format.map(String::from);
        self
    }
    fn history(mut self, kind: Kind, key: Option<Key>, n: usize) -> Case {
        for i in 0..n {
            self.before
                .push(kc(kind, key.clone(), ME, 1000 + i as i64, "h"));
        }
        self
    }
    fn run(mut self, kind: Kind, key: Option<Key>, id: &str) -> Case {
        self.new.push(kc(kind, key, ME, 5000, id));
        self
    }
    fn judge(&self) -> Verdict {
        let ids = ids(&[ME]);
        judge(&Inputs {
            before: &self.before,
            new: &self.new,
            ids: &ids,
            started: 4000,
            capped: false,
            rewritten: &HashSet::new(),
            config: &self.config,
            config_key: self.config_key.as_ref(),
            remembered: &self.remembered,
            config_changed: false,
        })
    }
}

#[test]
fn the_decision_table_for_the_kind() {
    use Kind::*;
    // (commit.gpgSign, gpg.format, history kind, run kind) → warning
    // expected (kind, source), or none.
    type Row<'a> = (
        Option<&'a str>,
        Option<&'a str>,
        Kind,
        Kind,
        Option<(Kind, Source)>,
    );
    let rows: &[Row] = &[
        (Some("true"), None, Gpg, Gpg, None),
        (Some("true"), None, Gpg, Ssh, Some((Gpg, Source::Config))),
        (Some("true"), None, Ssh, Gpg, None),
        (Some("true"), None, Ssh, Ssh, Some((Gpg, Source::Config))),
        (
            Some("true"),
            Some("ssh"),
            Gpg,
            Gpg,
            Some((Ssh, Source::Config)),
        ),
        (Some("true"), Some("ssh"), Gpg, Ssh, None),
        (Some("true"), Some("x509"), Gpg, X509, None),
        (
            Some("true"),
            Some("x509"),
            X509,
            Unsigned,
            Some((X509, Source::Config)),
        ),
        (Some("false"), None, Gpg, Unsigned, None),
        (
            Some("false"),
            None,
            Unsigned,
            Gpg,
            Some((Unsigned, Source::Config)),
        ),
        (None, None, Gpg, Gpg, None),
        (None, None, Gpg, Ssh, Some((Gpg, Source::History))),
        (None, Some("ssh"), Gpg, Ssh, Some((Gpg, Source::History))),
        (None, None, Unsigned, Gpg, Some((Unsigned, Source::History))),
        (Some("maybe"), None, Gpg, Ssh, Some((Gpg, Source::History))),
        (
            Some("true"),
            Some("bogus"),
            Ssh,
            Gpg,
            Some((Ssh, Source::History)),
        ),
    ];
    for (i, (sign, format, hist, run, want)) in rows.iter().enumerate() {
        let mut c = Case::new().history(*hist, None, 5).run(*run, None, "a");
        c.config.gpgsign = sign.map(String::from);
        c.config.format = format.map(String::from);
        let v = c.judge();
        let got = v
            .warning
            .as_ref()
            .map(|m| (m.expected.kind, m.expected.source));
        assert_eq!(got, *want, "row {i}");
        if let Some(m) = &v.warning {
            assert_eq!(m.commits[0].reason, Reason::Kind);
            let msg = m.message();
            match m.expected.source {
                Source::Config => assert!(msg.contains("git's config here"), "{msg}"),
                Source::History => assert!(msg.contains("your recent commits"), "{msg}"),
            }
        }
    }
    // Config unset and no majority: nothing is checked, whatever the run.
    let v = Case::new()
        .history(Gpg, None, 2)
        .history(Ssh, None, 2)
        .run(Unsigned, None, "a")
        .judge();
    assert_eq!(v, Verdict::default());
    // Config set and no history at all: still checked.
    let v = Case::new().sign("true", None).run(Ssh, None, "a").judge();
    assert_eq!(v.warning.unwrap().expected.kind, Gpg);
}

#[test]
fn the_decision_table_for_the_key() {
    use Kind::*;
    // user.signingKey comparable: the same key passes, another warns, by
    // fingerprint or id.
    let mut c = Case::new()
        .sign("true", None)
        .run(Gpg, Some(gpg_key(1)), "a");
    c.config_key = Some(gpg_key(1));
    let v = c.judge();
    assert_eq!((v.warning, v.notice), (None, None));
    assert_eq!(v.remember, [gpg_key(1)]);
    let mut c = Case::new()
        .sign("true", None)
        .history(Gpg, Some(gpg_key(2)), 5)
        .run(Gpg, Some(gpg_key(2)), "a");
    c.config_key = Some(gpg_key(1));
    let v = c.judge();
    let m = v.warning.expect("another key than user.signingKey");
    assert_eq!(m.commits[0].reason, Reason::Key);
    assert_eq!(m.expected.key, Some(gpg_key(1)));
    assert!(v.notice.is_none());
    assert!(
        v.remember.is_empty(),
        "neither the flagged key nor history unlike the config"
    );
    let msg = m.message();
    assert!(
        msg.contains(&format!("user.signingKey is {}", gpg_key(1).name())),
        "{msg}"
    );
    assert!(
        msg.contains(&format!("GPG key {}: aaaaaaa", gpg_key(2).name())),
        "{msg}"
    );
    let j = m.json();
    assert_eq!(j["expected_key"], gpg_key(1).name());
    assert_eq!(j["key_source"], "config");
    assert_eq!(j["commits"][0]["key"], gpg_key(2).name());
    assert_eq!(j["commits"][0]["reason"], "key");
    // An id-only signature matching the configured fingerprint passes.
    let low: [u8; 8] = fp(1, 20)[12..].try_into().unwrap();
    let mut c = Case::new()
        .sign("true", None)
        .run(Gpg, Some(Key::PgpId(low)), "a");
    c.config_key = Some(gpg_key(1));
    assert_eq!(c.judge().warning, None);
    // A configured key of another kind than expected is not used.
    let mut c = Case::new()
        .sign("true", Some("ssh"))
        .history(Ssh, Some(ssh_key(1)), 3)
        .run(Ssh, Some(ssh_key(1)), "a");
    c.config_key = Some(gpg_key(9));
    assert_eq!(c.judge().warning, None);
    // No comparable key: a key in your recent commits passes...
    let v = Case::new()
        .history(Ssh, Some(ssh_key(1)), 5)
        .run(Ssh, Some(ssh_key(1)), "a")
        .judge();
    assert_eq!((v.warning, v.notice), (None, None));
    // ...or a remembered one...
    let mut c = Case::new()
        .history(Ssh, Some(ssh_key(1)), 5)
        .run(Ssh, Some(ssh_key(2)), "a");
    c.remembered = vec![ssh_key(2)];
    let v = c.judge();
    assert_eq!((v.warning, v.notice), (None, None));
    // ...and one in neither gets a notice, grouping its commits, and is
    // to be remembered.
    let v = Case::new()
        .history(Ssh, Some(ssh_key(1)), 5)
        .run(Ssh, Some(ssh_key(2)), "a")
        .run(Ssh, Some(ssh_key(2)), "b")
        .run(Ssh, Some(ssh_key(1)), "c")
        .judge();
    assert!(v.warning.is_none());
    let n = v.notice.expect("a new key");
    assert_eq!(n.keys.len(), 1);
    assert_eq!(n.keys[0].key, ssh_key(2));
    assert_eq!(n.keys[0].commits.len(), 2);
    assert_eq!(n.expected.source, Source::History);
    assert!(v.remember.contains(&ssh_key(1)) && v.remember.contains(&ssh_key(2)));
    let msg = n.message();
    assert!(
        msg.contains(&ssh_key(2).name()) && msg.contains("aaaaaaa, bbbbbbb"),
        "{msg}"
    );
    // A signature that names no key, and X.509, are never key-checked.
    let v = Case::new().sign("true", None).run(Gpg, None, "a").judge();
    assert_eq!(v, Verdict::default());
    let v = Case::new()
        .sign("true", Some("x509"))
        .run(X509, None, "a")
        .judge();
    assert_eq!(v, Verdict::default());
    // A kind mismatch is named for its kind, and its key never remembered.
    let v = Case::new()
        .sign("true", None)
        .history(Gpg, Some(gpg_key(1)), 3)
        .run(Ssh, Some(ssh_key(5)), "a")
        .judge();
    assert_eq!(v.warning.unwrap().commits[0].reason, Reason::Kind);
    assert!(v.notice.is_none());
    assert_eq!(v.remember, [gpg_key(1)]);
}

/// Others' commits, whatever their kind or key, change nothing.
#[test]
fn a_team_others_kinds_and_keys_change_nothing() {
    let mut c = Case::new().history(Kind::Gpg, Some(gpg_key(1)), 4);
    for i in 0..30 {
        c.before
            .insert(0, kc(Kind::Ssh, Some(ssh_key(i)), OTHER, 900, "o"));
    }
    c.new.push(kc(Kind::Unsigned, None, OTHER, 5000, "x"));
    c.new
        .push(kc(Kind::Ssh, Some(ssh_key(40)), OTHER, 5000, "y"));
    let v = c.judge();
    assert_eq!(v, Verdict::default(), "only others' commits are new");
    let c2 = Case {
        new: vec![kc(Kind::Gpg, Some(gpg_key(1)), ME, 5000, "a")],
        ..c
    };
    let v = c2.judge();
    assert_eq!((v.warning, v.notice), (None, None));
    assert_eq!(v.remember, [gpg_key(1)], "never another's key");
}

/// Two machines, one email, two GPG keys: commits alternate, and neither
/// key is new.
#[test]
fn two_machines_two_keys_do_not_warn() {
    let mut c = Case::new();
    for i in 0..10 {
        let k = if i % 2 == 0 { gpg_key(1) } else { gpg_key(2) };
        c.before.push(kc(Kind::Gpg, Some(k), ME, 1000 + i, "h"));
    }
    for k in [1, 2] {
        let mut c = Case {
            config: c.config.clone(),
            before: c.before.clone(),
            new: vec![kc(Kind::Gpg, Some(gpg_key(k)), ME, 5000, "a")],
            config_key: None,
            remembered: vec![],
        };
        let v = c.judge();
        assert_eq!((v.warning, v.notice), (None, None), "key {k}");
        c.config = SigningConfig {
            gpgsign: Some("true".into()),
            ..Default::default()
        };
        let v = c.judge();
        assert_eq!((v.warning, v.notice), (None, None), "key {k}, config");
    }
}

// --- The store -----------------------------------------------------------

#[test]
fn the_store_is_private_bounded_and_never_fatal() {
    let tmp = tempfile::tempdir().unwrap();
    let s = Store::at(&tmp.path().join("keys"), Path::new("/repo/.git"));
    assert!(s.load().is_empty(), "missing");
    assert!(s.remember(&[gpg_key(1), ssh_key(1)]));
    assert_eq!(s.load(), [gpg_key(1), ssh_key(1)]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(s.file()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // Seen again: moved to the newest end.
    assert!(s.remember(&[gpg_key(1)]));
    assert_eq!(s.load(), [ssh_key(1), gpg_key(1)]);
    // Bounded: the oldest go.
    let many: Vec<Key> = (0..=255u8).map(ssh_key).collect();
    assert!(!s.remember(&many), "more than it keeps");
    let kept = s.load();
    assert_eq!(kept.len(), MAX_KEYS);
    assert_eq!(kept.last(), Some(&ssh_key(255)));
    // No temporary file is left behind.
    let names: Vec<_> = std::fs::read_dir(s.file().parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    // Malformed, wrong types, huge: read as empty, then written afresh.
    for bad in [
        "not json".to_string(),
        r#"{"keys": [1, null, "pgp4:zz", "ssh:SHA256:x"]}"#.to_string(),
        format!(r#"{{"keys": ["{}"]}}"#, "x".repeat(1 << 20)),
    ] {
        std::fs::write(s.file(), &bad).unwrap();
        assert!(s.load().is_empty());
        assert!(s.remember(&[gpg_key(3)]));
        assert_eq!(s.load(), [gpg_key(3)]);
    }
    // Different repositories, different files.
    let t = Store::at(&tmp.path().join("keys"), Path::new("/other/.git"));
    assert_ne!(s.file(), t.file());
    assert!(t.load().is_empty());
    // Unwritable: false, never a panic.
    #[cfg(unix)]
    {
        let blocked = tmp.path().join("file");
        std::fs::write(&blocked, "").unwrap();
        let u = Store::at(&blocked, Path::new("/repo/.git"));
        assert!(!u.remember(&[gpg_key(1)]));
        assert!(u.load().is_empty());
    }
}

// --- Against real repositories, with keys and config ----------------------

/// A repository whose git config (its own) signs with `format`.
fn signing_repo(format: &str) -> Repo {
    let r = Repo::new();
    r.git(&["config", "commit.gpgsign", "true"]);
    r.git(&["config", "gpg.format", format]);
    r
}

#[test]
fn a_new_key_gets_one_notice_then_silence() {
    need_git!();
    let r = signing_repo("ssh");
    for i in 0..4 {
        r.signed(&ssh_sig(1), ME, old(i), "history");
    }
    let s = r.start_in(&[]);
    let id = r.signed(&ssh_sig(2), ME, now(), "new machine");
    let rep = s.finish();
    assert_eq!(rep.warning, None);
    let n = rep.notice.expect("a notice for the new key");
    assert_eq!(n.keys[0].key, ssh_key(2));
    assert_eq!(n.keys[0].commits, [id]);
    assert!(n.remembered);
    assert_eq!(n.expected.source, Source::Config);
    assert!(
        n.message().contains("won't be named again"),
        "{}",
        n.message()
    );
    let j = n.json();
    assert_eq!(j["type"], "notice");
    assert_eq!(j["kind"], "new_signing_key");
    assert_eq!(j["keys"][0]["key"], ssh_key(2).name());
    // The next run with it: silent.
    let s = r.start_in(&[]);
    r.signed(&ssh_sig(2), ME, now(), "again");
    assert_eq!(s.finish(), Report::default());
    // The store file is the repository's, 0600.
    let files: Vec<_> = std::fs::read_dir(r.home().join("store")).unwrap().collect();
    assert_eq!(files.len(), 1);
}

/// Squash merges on github.com, then the branch pruned: your signed
/// commits leave every ref, and the remembered key keeps the run quiet.
#[test]
fn a_squash_merge_and_a_pruned_branch_stay_silent_thanks_to_memory() {
    need_git!();
    let r = signing_repo("openpgp");
    r.history(Kind::Unsigned, WEB_FLOW, 2);
    r.git(&["checkout", "-q", "-b", "feature"]);
    for i in 0..3 {
        r.signed(&gpg_sig(1), ME, old(10 + i), "work");
    }
    let s = r.start_in(&[]);
    r.signed(&gpg_sig(1), ME, now(), "more work");
    assert_eq!(
        s.finish(),
        Report::default(),
        "key 1 is in your recent commits"
    );
    // Squash-merged on github.com; the branch is gone.
    r.git(&["checkout", "-q", "main"]);
    r.signed(&gpg_sig(0), WEB_FLOW, now() - 50, "Squashed (#1)");
    r.git(&["branch", "-D", "feature"]);
    r.git(&["reflog", "expire", "--expire=now", "--all"]);
    // Without the memory, a run names the key (on a branch dropped after).
    r.git(&["checkout", "-q", "-b", "control"]);
    let mut fresh = isolated(&r.home(), &[]);
    fresh.store = Some(r.root.join("other-store"));
    let s = start_with(&r.dir, fresh).unwrap();
    r.signed(&gpg_sig(1), ME, now(), "control work");
    let rep = s.finish();
    assert_eq!(rep.notice.unwrap().keys[0].key, gpg_key(1));
    r.git(&["checkout", "-q", "main"]);
    r.git(&["branch", "-D", "control"]);
    // With it, silent.
    r.git(&["checkout", "-q", "-b", "next"]);
    let s = r.start_in(&[]);
    r.signed(&gpg_sig(1), ME, now(), "next work");
    assert_eq!(s.finish(), Report::default(), "remembered");
}

/// A rebase that keeps the old dates (`--committer-date-is-author-date`)
/// and drops the signatures is the run's: only a local branch reaches the
/// new commits. Fetched ones (a remote-tracking branch reaches them) are
/// not.
#[test]
fn a_rebase_that_keeps_dates_counts() {
    need_git!();
    let r = gpg_repo();
    let base = r.head().unwrap();
    let a = r.commit(Kind::Gpg, ME, old(50), "a");
    let b = r.commit(Kind::Gpg, ME, old(51), "b");
    let s = begin(&r.dir).unwrap();
    // The rewrite: same dates, unsigned now.
    r.git(&["update-ref", "HEAD", &base]);
    let a2 = r.commit(Kind::Unsigned, ME, old(50), "a");
    let b2 = r.commit(Kind::Unsigned, ME, old(51), "b");
    assert_ne!((a.as_str(), b.as_str()), (a2.as_str(), b2.as_str()));
    let m = s.finish().warning.expect("the rewrite counts");
    let named: Vec<&str> = m.commits.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(named, [b2.as_str(), a2.as_str()]);
    // The same commits fetched: a remote-tracking branch reaches them.
    let r = gpg_repo();
    let s = begin(&r.dir).unwrap();
    let x = r.commit(Kind::Unsigned, ME, old(50), "from the other machine");
    r.git(&["update-ref", "refs/remotes/origin/main", &x]);
    assert_eq!(s.finish().warning, None);
    // Fetched without a local branch moving: not the run's either.
    let r = gpg_repo();
    let s = begin(&r.dir).unwrap();
    let tip = r.head().unwrap();
    let y = r.commit(Kind::Unsigned, ME, old(50), "fetched");
    r.git(&["update-ref", "refs/remotes/origin/x", &y]);
    r.git(&["update-ref", "HEAD", &tip]);
    assert_eq!(s.finish().warning, None);
}

#[test]
fn config_changed_during_the_run_is_said() {
    need_git!();
    let r = signing_repo("openpgp");
    r.history(Kind::Gpg, ME, 4);
    let s = r.start_in(&[]);
    r.git(&["config", "gpg.format", "ssh"]);
    r.commit(Kind::Ssh, ME, now(), "after the change");
    let m = s
        .finish()
        .warning
        .expect("compared with the config at the start");
    assert_eq!(m.expected.kind, Kind::Gpg);
    assert_eq!(m.expected.source, Source::Config);
    assert!(m.config_changed);
    assert!(
        m.message().contains("changed during the run"),
        "{}",
        m.message()
    );
    assert_eq!(m.json()["config_changed"], true);
    // Unchanged: not said.
    let r = signing_repo("openpgp");
    let s = r.start_in(&[]);
    r.commit(Kind::Ssh, ME, now(), "x");
    let m = s.finish().warning.unwrap();
    assert!(!m.config_changed && !m.message().contains("changed during"));
}

/// Signing turned on only through `GIT_CONFIG_COUNT` (which CodeSmith's
/// git ignores) is read; `GIT_CONFIG_PARAMETERS` comes after it.
#[test]
fn signing_set_in_git_config_count_is_read() {
    need_git!();
    let r = Repo::new();
    r.history(Kind::Gpg, ME, 6);
    let count = [
        ("GIT_CONFIG_COUNT", "2"),
        ("GIT_CONFIG_KEY_0", "commit.gpgSign"),
        ("GIT_CONFIG_VALUE_0", "true"),
        ("GIT_CONFIG_KEY_1", "gpg.format"),
        ("GIT_CONFIG_VALUE_1", "ssh"),
    ];
    let s = r.start_in(&count);
    r.commit(Kind::Gpg, ME, now(), "gpg, like the history");
    let m = s.finish().warning.expect("the config says SSH");
    assert_eq!(
        (m.expected.kind, m.expected.source),
        (Kind::Ssh, Source::Config)
    );
    let mut both = count.to_vec();
    both.push(("GIT_CONFIG_PARAMETERS", "'gpg.format'='openpgp'"));
    let s = r.start_in(&both);
    r.commit(Kind::Gpg, ME, now(), "gpg");
    assert_eq!(s.finish(), Report::default());
    // Without the variables, the history decides (GPG): no warning.
    let s = r.start_in(&[]);
    r.commit(Kind::Gpg, ME, now(), "gpg");
    assert_eq!(s.finish(), Report::default());
}

/// `includeIf` in the global config, by folder and by branch.
#[test]
fn signing_set_through_include_if_is_read() {
    need_git!();
    let r = Repo::new();
    r.history(Kind::Ssh, ME, 5);
    let home = r.home();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("signing.inc"),
        "[commit]\n\tgpgsign = true\n[gpg]\n\tformat = openpgp\n",
    )
    .unwrap();
    std::fs::write(
        home.join(".gitconfig"),
        format!(
            "[includeIf \"gitdir:{}/\"]\n\tpath = {}\n",
            r.dir.display(),
            home.join("signing.inc").display()
        ),
    )
    .unwrap();
    let s = r.start_in(&[]);
    r.commit(Kind::Ssh, ME, now(), "ssh");
    let m = s.finish().warning.expect("the included file says GPG");
    assert_eq!(
        (m.expected.kind, m.expected.source),
        (Kind::Gpg, Source::Config)
    );
    // By branch: only on `release`.
    std::fs::write(
        home.join(".gitconfig"),
        format!(
            "[includeIf \"onbranch:release\"]\n\tpath = {}\n",
            home.join("signing.inc").display()
        ),
    )
    .unwrap();
    let s = r.start_in(&[]);
    r.commit(Kind::Ssh, ME, now(), "ssh on main");
    assert_eq!(s.finish(), Report::default(), "history: SSH");
    r.git(&["checkout", "-q", "-b", "release"]);
    let s = r.start_in(&[]);
    r.commit(Kind::Ssh, ME, now(), "ssh on release");
    assert!(s.finish().warning.is_some());
}

/// A configured key (`!`) catches a swap to another key of the same kind;
/// the machine's own config is never read.
#[test]
fn a_configured_key_catches_a_swap() {
    need_git!();
    let r = signing_repo("openpgp");
    r.git(&[
        "config",
        "user.signingkey",
        &format!("{}!", hex(&fp(1, 20))),
    ]);
    for i in 0..3 {
        r.signed(&gpg_sig(1), ME, old(i), "h");
    }
    let s = r.start_in(&[]);
    r.signed(&gpg_sig(1), ME, now(), "right key");
    assert_eq!(s.finish(), Report::default());
    let s = r.start_in(&[]);
    let id = r.signed(&gpg_sig(2), ME, now(), "wrong key");
    let m = s.finish().warning.expect("another key");
    assert_eq!(m.commits[0].id, id);
    assert_eq!(m.commits[0].reason, Reason::Key);
    assert_eq!(m.commits[0].key, Some(gpg_key(2)));
    // The flagged key was never remembered; the right one was.
    let stored: String = std::fs::read_dir(r.home().join("store"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect();
    assert!(stored.contains(&gpg_key(1).stored()), "{stored}");
    assert!(!stored.contains(&hex(&fp(2, 20))), "{stored}");
}

/// Control characters in config values never reach the message.
#[test]
fn control_characters_in_config_values() {
    need_git!();
    let r = Repo::new();
    r.history(Kind::Gpg, ME, 4);
    let s = r.start_in(&[
        ("GIT_CONFIG_COUNT", "3"),
        ("GIT_CONFIG_KEY_0", "commit.gpgsign"),
        ("GIT_CONFIG_VALUE_0", "true"),
        ("GIT_CONFIG_KEY_1", "gpg.format"),
        ("GIT_CONFIG_VALUE_1", "ssh\x1b[2J\u{202e}"),
        ("GIT_CONFIG_KEY_2", "user.signingkey"),
        ("GIT_CONFIG_VALUE_2", "\x1b]0;evil\x07!"),
    ]);
    r.commit(Kind::Ssh, ME, now(), "ssh");
    // The format is one git refuses: the history decides.
    let m = s.finish().warning.expect("SSH unlike the GPG history");
    assert_eq!(m.expected.source, Source::History);
    assert_eq!(m.expected.key, None);
    let msg = m.message();
    assert!(
        !msg.contains('\x1b') && !msg.contains('\u{202e}') && !msg.contains('\x07'),
        "{msg}"
    );
}
