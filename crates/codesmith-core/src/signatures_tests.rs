//! The signature check of `codesmith run`: the header classifier (with a
//! bounded property test), the judgement, and the whole check against
//! fixture repositories whose commits carry each kind of signature. The
//! signatures are dummy armour written straight into commit objects
//! (`git hash-object -t commit`): nothing verifies them, so no key is
//! needed. Fixture git never signs (`commit.gpgsign=false`).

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

fn ids(e: &[&str]) -> BTreeSet<String> {
    e.iter().map(|s| s.to_string()).collect()
}

fn c(kind: Kind, email: Option<&str>, time: Option<i64>) -> Commit {
    Commit {
        id: "a".repeat(40),
        kind,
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
    };
    let mut m = Mismatch {
        baseline: Kind::Gpg,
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
    assert!(s.contains("(GPG)"), "{s}");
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
    assert_eq!(j["baseline"], "gpg");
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
    assert!(n.into_inner() <= 1001);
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
    let s = start(&r.dir).unwrap();
    let id = r.commit(Kind::Ssh, ME, now(), "agent work");
    let m = s.finish().expect("a warning");
    assert_eq!(m.baseline, Kind::Gpg);
    assert_eq!(
        m.commits,
        [Flagged {
            id: id.clone(),
            kind: Kind::Ssh
        }]
    );
    assert_eq!(m.refs, ["refs/heads/main"]);
    assert!(!m.capped);
    let msg = m.message();
    assert!(msg.contains(&format!("SSH: {}", &id[..7])), "{msg}");
    assert!(msg.contains("(GPG)") && msg.contains("(at main)"), "{msg}");
}

#[test]
fn unsigned_after_signed_warns_and_only_the_odd_ones_are_named() {
    need_git!();
    let r = gpg_repo();
    let s = start(&r.dir).unwrap();
    let good = r.commit(Kind::Gpg, ME, now(), "signed");
    let bad = r.commit(Kind::Unsigned, ME, now(), "unsigned");
    let x = r.commit(Kind::X509, ME, now(), "x509");
    let m = s.finish().unwrap();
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
        let s = start(&r.dir).unwrap();
        r.commit(kind, ME, now(), "same");
        assert_eq!(s.finish(), None, "{kind:?}");
    }
    // Nothing committed at all.
    let r = gpg_repo();
    let s = start(&r.dir).unwrap();
    assert_eq!(s.finish(), None);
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
                s.finish()
            } else {
                s.finish_with(nobody)
            }
        };
        // Your SSH commit: as before, no warning.
        let s = start(&r.dir).unwrap();
        r.commit(Kind::Ssh, ME, now(), "mine");
        assert_eq!(finish(&s), None, "known: {known}");
        // A GPG one: unlike yours.
        let s = start(&r.dir).unwrap();
        let id = r.commit(Kind::Gpg, ME, now(), "odd");
        let m = finish(&s).unwrap();
        assert_eq!(m.baseline, Kind::Ssh);
        assert_eq!(m.commits[0].id, id);
        // A merge GitHub made during the run, pulled in, doesn't warn.
        let s = start(&r.dir).unwrap();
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
    let s = start(&r.dir).unwrap();
    r.git(&[
        "fetch",
        "-q",
        up.to_str().unwrap(),
        "main:refs/remotes/origin/main",
    ]);
    r.git(&["merge", "-q", "--ff-only", "refs/remotes/origin/main"]);
    assert_eq!(s.finish(), None);
}

#[test]
fn without_a_baseline_nothing_warns() {
    need_git!();
    // An empty repository: the run's first commits.
    let r = Repo::new();
    let s = start(&r.dir).unwrap();
    assert!(s.tips.refs.is_empty());
    r.commit(Kind::Ssh, ME, now(), "first");
    r.commit(Kind::Ssh, ME, now(), "second");
    assert_eq!(s.finish(), None);
    // Two earlier commits are too few.
    let r = Repo::new();
    r.history(Kind::Gpg, ME, 2);
    let s = start(&r.dir).unwrap();
    r.commit(Kind::Ssh, ME, now(), "x");
    assert_eq!(s.finish(), None);
    // No majority.
    let r = Repo::new();
    r.history(Kind::Gpg, ME, 3);
    r.history(Kind::Ssh, ME, 3);
    let s = start(&r.dir).unwrap();
    r.commit(Kind::Unsigned, ME, now(), "x");
    assert_eq!(s.finish(), None);
    // Only other people's commits.
    let r = Repo::new();
    r.history(Kind::Unsigned, OTHER, 10);
    let s = start(&r.dir).unwrap();
    r.commit(Kind::Gpg, ME, now(), "x");
    assert_eq!(s.finish(), None);
}

#[test]
fn a_branch_made_during_the_run() {
    need_git!();
    let r = gpg_repo();
    let s = start(&r.dir).unwrap();
    let base = r.head().unwrap();
    let id = r.object(&[&base], Kind::Ssh, ME, now(), "on a new branch");
    r.git(&["update-ref", "refs/heads/agent/new", &id]);
    // A branch with no new commit is nothing.
    r.git(&["branch", "agent/empty"]);
    let m = s.finish().unwrap();
    assert_eq!(m.commits[0].id, id);
    assert_eq!(m.refs, ["refs/heads/agent/new"]);
    assert!(m.message().contains("(at agent/new)"));
}

#[test]
fn an_amended_commit() {
    need_git!();
    let r = gpg_repo();
    let s = start(&r.dir).unwrap();
    let head = r.head().unwrap();
    let parent = r.git(&["rev-parse", "HEAD~1"]);
    let id = r.object(&[&parent], Kind::Ssh, ME, now(), "amended");
    r.git(&["update-ref", "HEAD", &id, &head]);
    let m = s.finish().unwrap();
    assert_eq!(m.commits.len(), 1);
    assert_eq!(m.commits[0].id, id);
}

#[test]
fn a_detached_head() {
    need_git!();
    let r = gpg_repo();
    r.git(&["checkout", "-q", "--detach"]);
    let s = start(&r.dir).unwrap();
    let id = r.commit(Kind::Ssh, ME, now(), "detached");
    assert_eq!(
        r.git(&["rev-parse", "main"]),
        r.git(&["rev-parse", "HEAD~1"])
    );
    let m = s.finish().unwrap();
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
        let m = s.finish().unwrap();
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
    assert!(start(&dir).is_none());
    assert!(start(&d.path().join("missing")).is_none());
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
    let s = start(&bare).unwrap();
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
    let m = s.finish().unwrap();
    assert_eq!(m.commits[0].id, id);
}

#[test]
fn a_sha256_repository() {
    need_git!();
    let r = Repo::init(&["--object-format=sha256"]);
    r.history(Kind::Gpg, ME, 4);
    let s = start(&r.dir).unwrap();
    let id = r.commit(Kind::Ssh, ME, now(), "sha256");
    assert_eq!(id.len(), 64);
    let m = s.finish().unwrap();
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
    let s = start(&r.dir).unwrap();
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
    let m = s.finish().unwrap();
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
    let s = start(&r.dir).unwrap();
    let base = r.head().unwrap();
    let ssh = r.commit(Kind::Ssh, ME, now(), "ssh");
    let decoy = r.object(&[&base], Kind::Gpg, ME, now(), "decoy");
    r.git(&["replace", &ssh, &decoy]);
    let m = s.finish().unwrap();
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
    let st = start(&r.dir).unwrap();
    let base = r.head().unwrap();
    let id = r.object(&[&base], Kind::Ssh, ME, now(), "x");
    // Moved without git, so no hook of the fixture's own runs.
    std::fs::write(r.dir.join(".git/refs/heads/main"), format!("{id}\n")).unwrap();
    let _ = std::fs::remove_file(&marker);
    assert!(st.finish().is_some());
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
    let s = start(&r.dir).unwrap();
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
    let m = s.finish().unwrap();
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
    let s = start(&r.dir).unwrap();
    r.git(&["update-ref", "-d", "refs/heads/doomed"]);
    let loose = r.dir.join(".git/objects").join(&gone[..2]).join(&gone[2..]);
    std::fs::remove_file(loose).unwrap();
    let id = r.commit(Kind::Ssh, ME, now(), "after");
    let m = s.finish().unwrap();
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
    let s = start(&r.dir).unwrap();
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
    let m = s.finish();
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
    let s = start(&r.dir).unwrap();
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
    assert_eq!(s.finish(), None);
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
    let s = start(&r.dir).unwrap();
    commit_in(&b, Kind::Ssh);
    assert_eq!(s.finish(), None);
    // Made during the run: the run's.
    let s = start(&r.dir).unwrap();
    r.git(&["worktree", "add", "-q", "-b", "mine", ".worktrees/mine"]);
    let id = commit_in(&r.dir.join(".worktrees/mine"), Kind::Ssh);
    let m = s.finish().expect("a warning");
    assert_eq!(m.commits[0].id, id);
    assert_eq!(m.refs, ["refs/heads/mine"]);
}

/// A signed merge of a signed tag with a long message: the `gpgsig` comes
/// after a `mergetag` header longer than any fixed cap, and is still read.
#[test]
fn a_signature_after_a_long_mergetag_is_read() {
    need_git!();
    let r = gpg_repo();
    let s = start(&r.dir).unwrap();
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
    let m = s.finish();
    assert_eq!(m, None, "{:?}", m.as_ref().map(|m| m.message()));
}

/// The stash and notes are bookkeeping, not the run's commits: an unsigned
/// stash commit doesn't warn.
#[test]
fn stash_and_notes_refs_do_not_warn() {
    need_git!();
    let r = gpg_repo();
    let s = start(&r.dir).unwrap();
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
    let m = s.finish();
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
    let s = start(&pc.dir).unwrap();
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
    let m = s.finish().expect("a warning");
    assert_eq!(m.commits[0].id, id);
    assert_eq!(packs(&pc.dir), before, "the check fetched");
    assert!(!loose.exists());
    assert!(!marker.exists(), "a program the repository names ran");
}
