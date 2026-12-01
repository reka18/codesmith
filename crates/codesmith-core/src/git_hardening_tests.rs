//! The hardened builder against repositories whose own config names a
//! program: for each setting (and the operations CodeSmith runs that could
//! reach it), a marker script must never run. Each case first shows that
//! plain git, given the same repository, does run it, so no case passes
//! for want of a working setup. Temporary repositories only, and never the
//! network: remotes are local paths, `file://` URLs or hosts that never
//! resolve, and `ssh` is a fake one first on `PATH`.
#![cfg(unix)]

use super::*;
use std::path::PathBuf;
use std::process::{Output, Stdio};

/// A temporary folder with the marker script `evil` in it.
struct Lab {
    dir: tempfile::TempDir,
    evil: String,
    marker: PathBuf,
}

impl Lab {
    fn new() -> Lab {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("MARKER");
        let evil = dir.path().join("evil.sh");
        script(
            &evil,
            &format!("echo \"$0 $*\" >> '{}'\nexit 1\n", marker.display()),
        );
        Lab {
            evil: evil.display().to_string(),
            marker,
            dir,
        }
    }

    fn path(&self, p: &str) -> PathBuf {
        self.dir.path().join(p)
    }

    /// Whether the marker script ran since the last call (and forget it).
    fn ran(&self) -> bool {
        let ran = self.marker.exists();
        let _ = std::fs::remove_file(&self.marker);
        ran
    }

    /// A folder of programs to put first on `PATH`: a remote helper
    /// `git-remote-evil` that runs the marker, and a fake `ssh` that
    /// records its arguments in `SSH` and fails.
    fn bin(&self) -> PathBuf {
        let bin = self.path("bin");
        if !bin.exists() {
            std::fs::create_dir(&bin).unwrap();
            script(
                &bin.join("git-remote-evil"),
                &format!("exec '{}' \"$@\"\n", self.evil),
            );
            script(
                &bin.join("ssh"),
                &format!("echo \"$*\" >> '{}'\nexit 1\n", self.path("SSH").display()),
            );
        }
        bin
    }

    fn path_with_bin(&self) -> String {
        format!(
            "{}:{}",
            self.bin().display(),
            std::env::var("PATH").unwrap_or_default()
        )
    }
}

fn script(p: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(p, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Fixture git: unsigned, a fixed identity.
fn fx(dir: &Path, args: &[&str]) -> Output {
    let mut c = fixture();
    c.current_dir(dir)
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .stdin(Stdio::null());
    c.output().unwrap()
}

fn fx_ok(dir: &Path, args: &[&str]) -> String {
    let o = fx(dir, args);
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// Set `key` in the repository's own config (`--add`: values accumulate).
fn plant(repo: &Path, key: &str, value: &str) {
    fx_ok(repo, &["config", "--add", key, value]);
}

/// A repository at `p` with one commit of `a`.
fn repo(p: &Path) {
    std::fs::create_dir_all(p).unwrap();
    fx_ok(p, &["init", "-q"]);
    std::fs::write(p.join("a"), "a\n").unwrap();
    fx_ok(p, &["add", "a"]);
    fx_ok(p, &["commit", "-qm", "a"]);
}

/// Run a built command with the given arguments.
fn run(mut c: Command, args: &[&str]) -> Output {
    c.args(args).stdin(Stdio::null()).output().unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Make `f` look changed to git without changing it, so `status` hashes
/// it again (through any clean filter).
fn touch(f: &Path) {
    let file = std::fs::File::options().write(true).open(f).unwrap();
    let t = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let old = file.metadata().unwrap().modified().unwrap();
    file.set_modified(if old > t {
        t
    } else {
        old - std::time::Duration::from_secs(60)
    })
    .unwrap();
}

/// A source repository `src` and a repository `dst` whose `origin` is it.
fn pair(lab: &Lab, url: impl Fn(&Path) -> String) -> (PathBuf, PathBuf) {
    let src = lab.path("src");
    let dst = lab.path("dst");
    repo(&src);
    std::fs::create_dir_all(&dst).unwrap();
    fx_ok(&dst, &["init", "-q"]);
    plant(&dst, "remote.origin.url", &url(&src));
    plant(
        &dst,
        "remote.origin.fetch",
        "+refs/heads/*:refs/remotes/origin/*",
    );
    (src, dst)
}

fn path_url(p: &Path) -> String {
    p.display().to_string()
}

fn file_url(p: &Path) -> String {
    format!("file://{}", p.display())
}

// ----- transports ----------------------------------------------------------

/// The reviewer's case: git takes the first `remote.<name>.uploadpack`,
/// so the override the builder appended lost to the repository's own and a
/// hardened fetch ran the program it names.
#[test]
fn a_hardened_fetch_never_runs_the_repositorys_uploadpack() {
    for url in [path_url as fn(&Path) -> String, file_url] {
        let lab = Lab::new();
        let (src, dst) = pair(&lab, url);
        plant(&dst, "remote.origin.uploadpack", &lab.evil);

        // What the builder did before: an override after the repository's
        // value. Git keeps the first and runs the program.
        let mut old = fixture();
        old.current_dir(&dst)
            .env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", "remote.origin.uploadpack")
            .env("GIT_CONFIG_VALUE_0", "")
            .env("GIT_CONFIG_KEY_1", "remote.origin.uploadpack")
            .env("GIT_CONFIG_VALUE_1", "git-upload-pack");
        let o = run(
            old,
            &["-c", "protocol.file.allow=always", "fetch", "origin"],
        );
        assert!(stderr(&o).contains("using the first"), "{}", stderr(&o));
        assert!(lab.ran(), "plain git runs the repository's uploadpack");

        // A remote command is refused before git starts, naming the key.
        let o = run(remote_command(&dst, true), &["fetch", "origin"]);
        assert!(!o.status.success());
        let e = stderr(&o);
        assert!(e.contains("codesmith refused git here"), "{e}");
        assert!(e.contains("remote.origin.uploadpack"), "{e}");
        assert!(!lab.ran(), "{e}");
        // So is every other command there, and an explicit URL.
        let src_url = url(&src);
        for args in [
            vec!["fetch", src_url.as_str()],
            vec!["ls-remote", "origin"],
            vec!["fetch", "--all"],
            vec!["rev-parse", "--git-dir"],
        ] {
            let o = run(remote_command(&dst, true), &args);
            assert!(!o.status.success(), "{args:?}");
            assert!(!lab.ran(), "{args:?}");
        }
        // A local command can reach no transport at all.
        for args in [vec!["fetch", "origin"], vec!["ls-remote", "origin"]] {
            let o = run(command(&dst), &args);
            assert!(!o.status.success(), "{args:?}");
            assert!(!lab.ran(), "{args:?}: {}", stderr(&o));
        }
        // But the repository's local commands still work.
        let o = run(command(&dst), &["status", "--porcelain"]);
        assert!(o.status.success(), "{}", stderr(&o));

        // Without the setting, the same fetch works.
        fx_ok(&dst, &["config", "--unset-all", "remote.origin.uploadpack"]);
        let o = run(remote_command(&dst, true), &["fetch", "origin"]);
        assert!(o.status.success(), "{}", stderr(&o));
        assert!(!lab.ran());
    }
}

/// The setting under a remote named by its URL applies to `git fetch
/// <url>`; it is refused the same way, whatever the name holds.
#[test]
fn an_uploadpack_under_any_remote_name_is_refused() {
    for name in ["evil", "a b", "x=y.z", "ünï", "-o", "..", "file:///x"] {
        let lab = Lab::new();
        let (src, dst) = pair(&lab, path_url);
        plant(&dst, &format!("remote.{name}.uploadpack"), &lab.evil);
        let o = run(remote_command(&dst, true), &["fetch", &path_url(&src)]);
        assert!(!o.status.success(), "{name}");
        let e = stderr(&o);
        assert!(e.contains("codesmith refused git here"), "{name}: {e}");
        assert!(!e.contains('\u{1b}'));
        assert!(!lab.ran(), "{name}");
    }
}

#[test]
fn a_hardened_push_never_runs_the_repositorys_receivepack() {
    let lab = Lab::new();
    let (src, dst) = pair(&lab, path_url);
    fx_ok(&src, &["config", "receive.denyCurrentBranch", "ignore"]);
    fx_ok(&dst, &["fetch", "-q", "origin"]);
    fx_ok(&dst, &["checkout", "-q", "-b", "x", "origin/main"]);
    plant(&dst, "remote.origin.receivepack", &lab.evil);
    fx(&dst, &["push", "origin", "HEAD:refs/heads/y"]);
    assert!(lab.ran(), "plain git runs the repository's receivepack");
    for c in [remote_command(&dst, true), command(&dst)] {
        let o = run(c, &["push", "origin", "HEAD:refs/heads/y"]);
        assert!(!o.status.success());
        assert!(!lab.ran(), "{}", stderr(&o));
    }
}

/// `core.gitProxy` is matched in order and the first wins.
#[test]
fn a_hardened_fetch_never_runs_the_repositorys_git_proxy() {
    let lab = Lab::new();
    let (_src, dst) = pair(&lab, |_| "git://127.0.0.1:1/x".into());
    plant(&dst, "core.gitProxy", &lab.evil);
    fx(&dst, &["fetch", "origin"]);
    assert!(lab.ran(), "plain git runs the repository's proxy");
    for c in [remote_command(&dst, false), command(&dst)] {
        let o = run(c, &["fetch", "origin"]);
        assert!(!o.status.success());
        assert!(!lab.ran(), "{}", stderr(&o));
    }
    // A "for <domain>" entry is refused the same way.
    fx_ok(&dst, &["config", "--unset-all", "core.gitProxy"]);
    plant(
        &dst,
        "core.gitProxy",
        &format!("{} for 127.0.0.1", lab.evil),
    );
    let o = run(remote_command(&dst, false), &["fetch", "origin"]);
    assert!(stderr(&o).contains("codesmith refused git here"));
    assert!(!lab.ran());
}

/// `core.sshCommand` is last-value: the override wins, and git runs the
/// user's ssh (here the fake one on `PATH`).
#[test]
fn a_hardened_fetch_runs_the_users_ssh_not_the_repositorys() {
    let lab = Lab::new();
    let (_src, dst) = pair(&lab, |_| "ssh://example.invalid/x".into());
    plant(&dst, "core.sshCommand", &lab.evil);
    let mut c = fixture();
    c.current_dir(&dst)
        .env_remove("GIT_SSH")
        .env_remove("GIT_SSH_COMMAND");
    run(c, &["fetch", "origin"]);
    assert!(lab.ran(), "plain git runs the repository's ssh command");
    let mut c = remote_command(&dst, false);
    c.env("PATH", lab.path_with_bin())
        .env_remove("GIT_SSH")
        .env_remove("GIT_SSH_COMMAND");
    let o = run(c, &["fetch", "origin"]);
    assert!(!o.status.success());
    assert!(!lab.ran(), "{}", stderr(&o));
}

/// Remote helpers (`<name>::` URLs, `remote.*.vcs`) are programs found on
/// `PATH`: none is an allowed transport, so none starts.
#[test]
fn no_remote_helper_runs() {
    let lab = Lab::new();
    let (_src, dst) = pair(&lab, |_| "evil::x".into());
    let mut c = fixture();
    c.current_dir(&dst).env("PATH", lab.path_with_bin());
    run(c, &["fetch", "origin"]);
    assert!(lab.ran(), "plain git runs the helper");
    let check = |what: &str| {
        for c in [remote_command(&dst, true), command(&dst)] {
            let mut c = c;
            c.env("PATH", lab.path_with_bin());
            let o = run(c, &["fetch", "origin"]);
            assert!(!o.status.success(), "{what}");
            assert!(!lab.ran(), "{what}: {}", stderr(&o));
        }
    };
    check("evil:: URL");
    fx_ok(
        &dst,
        &["config", "remote.origin.url", "https://example.invalid/x"],
    );
    plant(&dst, "remote.origin.vcs", "evil");
    check("remote.origin.vcs");
    fx_ok(&dst, &["config", "--unset", "remote.origin.vcs"]);
    plant(&dst, "url.evil::x.insteadOf", "https://example.invalid/x");
    check("url.insteadOf to a helper");
    // A repository allowing a transport by name changes nothing.
    plant(&dst, "protocol.evil.allow", "always");
    plant(&dst, "protocol.allow", "always");
    check("protocol.evil.allow");
}

#[test]
fn no_ext_transport_runs_whatever_the_repository_allows() {
    let lab = Lab::new();
    let (_src, dst) = pair(&lab, |_| "https://example.invalid/x".into());
    let ext = format!("ext::{} %S", lab.evil);
    plant(
        &dst,
        &format!("url.{ext}.insteadOf"),
        "https://example.invalid/",
    );
    plant(&dst, "protocol.ext.allow", "always");
    fx(&dst, &["fetch", "origin"]);
    assert!(lab.ran(), "plain git runs the ext command");
    for c in [remote_command(&dst, true), command(&dst)] {
        let o = run(c, &["fetch", "origin"]);
        assert!(!o.status.success());
        assert!(!lab.ran(), "{}", stderr(&o));
    }
}

/// `file://` and plain paths only when the reference is local.
#[test]
fn the_file_transport_needs_allow_file() {
    let lab = Lab::new();
    for url in [path_url as fn(&Path) -> String, file_url] {
        let (_src, dst) = pair(&lab, url);
        let o = run(remote_command(&dst, false), &["fetch", "origin"]);
        assert!(!o.status.success());
        assert!(stderr(&o).contains("not allowed"), "{}", stderr(&o));
        let o = run(remote_command(&dst, true), &["fetch", "origin"]);
        assert!(o.status.success(), "{}", stderr(&o));
        std::fs::remove_dir_all(lab.path("src")).unwrap();
        std::fs::remove_dir_all(lab.path("dst")).unwrap();
    }
}

#[test]
fn a_hardened_fetch_never_runs_the_alternate_refs_command() {
    let lab = Lab::new();
    let (_src, dst) = pair(&lab, path_url);
    let alt = lab.path("alt");
    repo(&alt);
    std::fs::write(
        dst.join(".git/objects/info/alternates"),
        format!("{}\n", alt.join(".git/objects").display()),
    )
    .unwrap();
    plant(&dst, "core.alternateRefsCommand", &lab.evil);
    // Hardened first, so the plain fetch after it still has work to do.
    let o = run(remote_command(&dst, true), &["fetch", "origin"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(!lab.ran());
    fx_ok(&dst, &["update-ref", "-d", "refs/remotes/origin/main"]);
    fx_ok(&dst, &["gc", "-q", "--prune=now"]);
    let alt2 = lab.path("dst2");
    fx_ok(lab.dir.path(), &["init", "-q", "dst2"]);
    plant(&alt2, "remote.origin.url", &path_url(&lab.path("src")));
    plant(
        &alt2,
        "remote.origin.fetch",
        "+refs/heads/*:refs/remotes/origin/*",
    );
    std::fs::write(
        alt2.join(".git/objects/info/alternates"),
        format!("{}\n", alt.join(".git/objects").display()),
    )
    .unwrap();
    plant(&alt2, "core.alternateRefsCommand", &lab.evil);
    fx(&alt2, &["fetch", "origin"]);
    assert!(lab.ran(), "plain git runs the alternate refs command");
}

/// A partial clone fetches a missing object from its promisor remote on
/// demand: the only way a local command reaches a transport.
#[test]
fn a_local_command_never_fetches_a_missing_object() {
    let lab = Lab::new();
    let src = lab.path("src");
    repo(&src);
    fx_ok(&src, &["config", "uploadpack.allowFilter", "true"]);
    fx_ok(
        lab.dir.path(),
        &[
            "clone",
            "-q",
            "--filter=blob:none",
            "--no-checkout",
            &file_url(&src),
            "dst",
        ],
    );
    let dst = lab.path("dst");
    plant(&dst, "remote.origin.uploadpack", &lab.evil);
    fx(&dst, &["cat-file", "-p", "HEAD:a"]);
    assert!(lab.ran(), "plain git fetches the missing blob");
    for args in [
        vec!["cat-file", "-p", "HEAD:a"],
        vec!["show", "HEAD"],
        vec!["log", "-p"],
        vec!["diff", "HEAD", "--"],
    ] {
        let o = run(command(&dst), &args);
        assert!(!lab.ran(), "{args:?}: {}", stderr(&o));
    }
}

/// The source of a local fetch is read by `git-upload-pack`; git itself
/// only honours `uploadpack.packObjectsHook` from the user's own config.
#[test]
fn a_source_repositorys_pack_objects_hook_never_runs() {
    let lab = Lab::new();
    let (src, dst) = pair(&lab, file_url);
    plant(&src, "uploadpack.packObjectsHook", &lab.evil);
    let o = run(remote_command(&dst, true), &["fetch", "origin"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(!lab.ran());
}

#[test]
fn credential_helpers_and_askpass_never_run() {
    let lab = Lab::new();
    let r = lab.path("r");
    repo(&r);
    let fill = |c: Command| {
        let mut c = c;
        c.args(["credential", "fill"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = c.spawn().unwrap();
        use std::io::Write;
        let _ = child
            .stdin
            .take()
            .unwrap()
            .write_all(b"protocol=https\nhost=example.invalid\n\n");
        child.wait().unwrap();
    };
    for (key, value) in [
        ("credential.helper", lab.evil.clone()),
        ("credential.helper", format!("!{}", lab.evil)),
        (
            "credential.https://example.invalid.helper",
            lab.evil.clone(),
        ),
        ("core.askPass", lab.evil.clone()),
    ] {
        plant(&r, key, &value);
        let mut plain = fixture();
        plain
            .current_dir(&r)
            .env_remove("GIT_ASKPASS")
            .env_remove("SSH_ASKPASS");
        fill(plain);
        assert!(lab.ran(), "plain git runs {key}");
        let mut c = remote_command(&r, false);
        c.env_remove("GIT_ASKPASS").env_remove("SSH_ASKPASS");
        fill(c);
        fill(command(&r));
        assert!(!lab.ran(), "{key}");
        fx_ok(&r, &["config", "--unset-all", key]);
    }
}

// ----- local operations ----------------------------------------------------

/// The local commands CodeSmith runs, as its callers spell them.
fn local_ops(r: &Path) -> Vec<Vec<String>> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut diff = vec!["diff"];
    diff.extend(DIFF_SAFETY);
    let mut diff_head = diff.clone();
    diff_head.push("HEAD");
    let mut log = vec!["log", "-p"];
    log.extend(DIFF_SAFETY);
    let mut show = vec!["show"];
    show.extend(DIFF_SAFETY);
    let _ = r;
    vec![
        s(&["status", "--porcelain", SUBMODULE_SAFETY]),
        s(&diff),
        s(&diff_head),
        s(&log),
        s(&show),
        s(&[
            "diff",
            "--no-renames",
            "--no-ext-diff",
            "--name-status",
            "-z",
        ]),
        s(&["status", "--porcelain"]),
        s(&["diff"]),
        s(&["diff", "HEAD"]),
        s(&["log", "-p"]),
        s(&["show"]),
        s(&["log", "--format=%H %G?"]),
        s(&["cat-file", "-p", "HEAD:a"]),
        s(&["for-each-ref"]),
        s(&["worktree", "list", "--porcelain"]),
        s(&["rev-parse", "--show-toplevel"]),
    ]
}

/// Run every local op in `r` (and touch its files first, so status hashes
/// them again); true when the marker ran, with the op that ran it.
fn run_local_ops(lab: &Lab, r: &Path) -> Option<String> {
    for op in local_ops(r) {
        for f in ["a", "b"] {
            if r.join(f).is_file() {
                touch(&r.join(f));
            }
        }
        let args: Vec<&str> = op.iter().map(String::as_str).collect();
        run(command(r), &args);
        if lab.ran() {
            return Some(op.join(" "));
        }
    }
    None
}

#[test]
fn hooks_never_run() {
    let lab = Lab::new();
    let r = lab.path("r");
    repo(&r);
    let hooks = lab.path("hooks");
    std::fs::create_dir(&hooks).unwrap();
    for h in [
        "post-checkout",
        "reference-transaction",
        "pre-commit",
        "commit-msg",
        "post-commit",
        "post-index-change",
        "pre-auto-gc",
    ] {
        script(&hooks.join(h), &format!("exec '{}' {h}\n", lab.evil));
        script(
            &r.join(".git/hooks").join(h),
            &format!("exec '{}' {h}\n", lab.evil),
        );
    }
    fx(&r, &["checkout", "-q", "-b", "plain"]);
    assert!(lab.ran(), "plain git runs the repository's hooks");
    let commit = [
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "-c",
        "commit.gpgsign=false",
    ];
    let check = |what: &str| {
        let wt = lab.path(&format!("wt-{what}"));
        let wt = wt.display().to_string();
        let ops: Vec<Vec<&str>> = vec![
            vec!["checkout", "-q", "-b", what],
            vec!["update-ref", "refs/heads/u", "HEAD"],
            [
                &commit[..],
                &["commit", "-q", "--allow-empty", "-m", "m"][..],
            ]
            .concat(),
            vec!["worktree", "add", "-q", "--detach", &wt],
            vec!["add", "a"],
        ];
        for op in ops {
            let o = run(command(&r), &op);
            assert!(!lab.ran(), "{what}: {op:?}: {}", stderr(&o));
        }
    };
    check("default");
    plant(&r, "core.hooksPath", &hooks.display().to_string());
    check("hookspath");
}

/// Settings that name a program a local operation may run, each set to
/// the marker in the repository's own config (`.gitattributes` there
/// names the driver `x` for every file).
const LOCAL_SETTINGS: &[&str] = &[
    "core.fsmonitor",
    "filter.x.clean",
    "filter.x.smudge",
    "filter.x.process",
    "diff.external",
    "diff.x.command",
    "diff.x.textconv",
    "core.pager",
    "pager.log",
    "pager.status",
    "gpg.program",
    "interactive.diffFilter",
];

#[test]
fn local_settings_naming_programs_never_run() {
    for &key in LOCAL_SETTINGS {
        let lab = Lab::new();
        let r = lab.path("r");
        repo(&r);
        std::fs::write(r.join(".gitattributes"), "* filter=x diff=x\n").unwrap();
        std::fs::write(r.join("b"), "b\n").unwrap();
        fx_ok(
            &r,
            &["-c", "filter.x.clean=cat", "add", ".gitattributes", "b"],
        );
        fx_ok(&r, &["commit", "-qm", "attributes"]);
        std::fs::write(r.join("a"), "changed\n").unwrap();
        plant(&r, key, &lab.evil);
        if let Some(op) = run_local_ops(&lab, &r) {
            panic!("{key}: `{op}` ran the marker");
        }
        // Writing ops: a checkout (smudge), an add (clean).
        for op in [vec!["checkout", "--", "b"], vec!["add", "b"]] {
            touch(&r.join("b"));
            run(command(&r), &op);
            assert!(!lab.ran(), "{key}: {op:?}");
        }
    }
}

/// The controls for [`local_settings_naming_programs_never_run`]: plain
/// git runs each setting's program in one of those operations (the pager
/// settings excepted: git starts no pager without a terminal).
#[test]
fn plain_git_runs_the_local_settings() {
    for &key in LOCAL_SETTINGS {
        if key.contains("pager") || key == "interactive.diffFilter" {
            continue;
        }
        let lab = Lab::new();
        let r = lab.path("r");
        repo(&r);
        std::fs::write(r.join(".gitattributes"), "* filter=x diff=x\n").unwrap();
        std::fs::write(r.join("b"), "b\n").unwrap();
        fx_ok(
            &r,
            &["-c", "filter.x.clean=cat", "add", ".gitattributes", "b"],
        );
        fx_ok(&r, &["commit", "-qm", "attributes"]);
        sign(&r, "openpgp");
        std::fs::write(r.join("a"), "changed\n").unwrap();
        plant(&r, key, &lab.evil);
        let mut ran = false;
        for op in [
            vec!["status", "--porcelain"],
            vec!["diff"],
            vec!["diff", "--textconv"],
            vec!["log", "--format=%G?"],
            vec!["checkout", "--", "b"],
        ] {
            touch(&r.join("a"));
            touch(&r.join("b"));
            fx(&r, &op);
            ran |= lab.ran();
        }
        assert!(ran, "plain git never ran {key}");
    }
}

/// A commit on `HEAD` with a (fake) signature of `kind` (`openpgp`,
/// `ssh`, `x509`), so verifying it runs the configured program.
fn sign(r: &Path, kind: &str) {
    let armour = match kind {
        "ssh" => "SSH SIGNATURE",
        "x509" => "SIGNED MESSAGE",
        _ => "PGP SIGNATURE",
    };
    let head = fx_ok(r, &["cat-file", "commit", "HEAD"]);
    let (headers, message) = head.split_once("\n\n").unwrap();
    let sig = format!("gpgsig -----BEGIN {armour}-----\n \n AAAA\n -----END {armour}-----");
    let body = format!("{headers}\n{sig}\n\n{message}");
    let f = r.join(".git/signed");
    std::fs::write(&f, body).unwrap();
    let id = fx_ok(
        r,
        &[
            "hash-object",
            "-t",
            "commit",
            "-w",
            &f.display().to_string(),
        ],
    );
    fx_ok(r, &["update-ref", "HEAD", id.trim()]);
}

#[test]
fn signature_programs_never_run() {
    for (kind, key) in [
        ("openpgp", "gpg.program"),
        ("openpgp", "gpg.openpgp.program"),
        ("ssh", "gpg.ssh.program"),
        ("x509", "gpg.x509.program"),
    ] {
        let lab = Lab::new();
        let r = lab.path("r");
        repo(&r);
        sign(&r, kind);
        let signers = lab.path("signers");
        std::fs::write(&signers, "t@t ssh-ed25519 AAAA\n").unwrap();
        plant(
            &r,
            "gpg.ssh.allowedSignersFile",
            &signers.display().to_string(),
        );
        plant(&r, key, &lab.evil);
        fx(&r, &["log", "--format=%G?"]);
        assert!(lab.ran(), "plain git runs {key}");
        plant(&r, "log.showSignature", "true");
        for op in [
            vec!["log", "--format=%G?"],
            vec!["log", "-1"],
            vec!["show", "-s"],
            vec!["verify-commit", "HEAD"],
        ] {
            let o = run(command(&r), &op);
            assert!(!lab.ran(), "{key}: {op:?}: {}", stderr(&o));
        }
    }
}

#[test]
fn editors_never_run() {
    for key in ["core.editor", "sequence.editor"] {
        let lab = Lab::new();
        let r = lab.path("r");
        repo(&r);
        plant(&r, key, &lab.evil);
        let mut plain = fixture();
        plain
            .current_dir(&r)
            .env_remove("GIT_EDITOR")
            .env_remove("GIT_SEQUENCE_EDITOR");
        // An identity on the command line: a machine without one (CI)
        // stops both before the editor.
        let mut op = vec![
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ];
        if key == "core.editor" {
            op.extend(["commit", "--allow-empty"]);
        } else {
            op.extend(["rebase", "-i", "--root"]);
        }
        let op = &op[..];
        run(plain, op);
        assert!(lab.ran(), "plain git runs {key}");
        let o = run(command(&r), op);
        assert!(!lab.ran(), "{key}: {}", stderr(&o));
    }
}

/// An included file is listed in the scope of the file that includes it.
#[test]
fn settings_from_included_files_never_run() {
    for include in [
        "include.path",
        "includeIf.onbranch:main.path",
        "includeIf.gitdir:/.path",
    ] {
        let lab = Lab::new();
        let r = lab.path("r");
        repo(&r);
        let inc = lab.path("inc.cfg");
        std::fs::write(
            &inc,
            format!(
                "[core]\n\tfsmonitor = {}\n[remote \"origin\"]\n\tuploadpack = {}\n",
                lab.evil, lab.evil
            ),
        )
        .unwrap();
        plant(&r, include, &inc.display().to_string());
        plant(&r, "remote.origin.url", &file_url(&lab.path("r")));
        fx(&r, &["status"]);
        assert!(lab.ran(), "plain git reads {include}");
        if let Some(op) = run_local_ops(&lab, &r) {
            panic!("{include}: `{op}` ran the marker");
        }
        let o = run(remote_command(&r, true), &["fetch", "origin"]);
        assert!(
            stderr(&o).contains("remote.origin.uploadpack"),
            "{}",
            stderr(&o)
        );
        assert!(!lab.ran());
    }
}

/// Git never lets an alias replace a built-in command.
#[test]
fn aliases_never_replace_the_commands_codesmith_runs() {
    let lab = Lab::new();
    let r = lab.path("r");
    repo(&r);
    for cmd in ["status", "diff", "log", "show", "fetch", "rev-parse"] {
        plant(&r, &format!("alias.{cmd}"), &format!("!{}", lab.evil));
    }
    assert_eq!(run_local_ops(&lab, &r), None);
}

/// A submodule is another repository, with its own config, which git
/// reads when it runs `git status` inside it to see whether its files
/// changed; the submodule's `ignore` setting (in `.gitmodules` or the
/// superproject's config, both the repository's) beats the
/// `diff.ignoreSubmodules` default, so callers pass `SUBMODULE_SAFETY`.
#[test]
fn a_submodules_own_config_never_runs_a_program() {
    for ignore in [None, Some(".gitmodules"), Some("config")] {
        let lab = Lab::new();
        let sub = lab.path("sub");
        repo(&sub);
        std::fs::write(sub.join(".gitattributes"), "a filter=x\n").unwrap();
        fx_ok(&sub, &["add", ".gitattributes"]);
        fx_ok(&sub, &["commit", "-qm", "attributes"]);
        let sup = lab.path("sup");
        repo(&sup);
        fx_ok(&sup, &["submodule", "add", "-q", &path_url(&sub), "s"]);
        fx_ok(&sup, &["commit", "-qm", "s"]);
        match ignore {
            Some(".gitmodules") => {
                fx_ok(
                    &sup,
                    &["config", "-f", ".gitmodules", "submodule.s.ignore", "none"],
                );
            }
            Some(_) => plant(&sup, "submodule.s.ignore", "none"),
            None => {}
        }
        plant(&sup.join("s"), "filter.x.clean", &lab.evil);
        plant(&sup.join("s"), "core.fsmonitor", &lab.evil);
        plant(&sup, "submodule.recurse", "true");
        touch(&sup.join("s/a"));
        fx(&sup, &["status", "--porcelain"]);
        assert!(lab.ran(), "plain git runs the submodule's programs");
        let mut diff = vec!["diff"];
        diff.extend(DIFF_SAFETY);
        let mut diff_head = diff.clone();
        diff_head.push("HEAD");
        for op in [
            vec!["status", "--porcelain", SUBMODULE_SAFETY],
            vec![
                "status",
                "--porcelain=v1",
                "--untracked-files=normal",
                SUBMODULE_SAFETY,
            ],
            diff,
            diff_head,
            vec!["checkout", "-q", "-b", "other"],
        ] {
            touch(&sup.join("s/a"));
            let o = run(command(&sup), &op);
            assert!(!lab.ran(), "{ignore:?}: {op:?}: {}", stderr(&o));
        }
        if ignore.is_none() {
            // The fixed default covers a caller that forgot the option.
            for op in [vec!["status", "--porcelain"], vec!["diff"]] {
                touch(&sup.join("s/a"));
                run(command(&sup), &op);
                assert!(!lab.ran(), "{op:?}");
            }
        }
    }
}

// ----- the plan --------------------------------------------------------------

#[test]
fn first_value_settings_are_recognised() {
    for k in [
        "remote.origin.uploadpack",
        "remote.a b.receivepack",
        "remote.x.y.uploadpack",
        "core.gitproxy",
    ] {
        assert!(first_wins(k), "{k}");
    }
    for k in [
        "remote.origin.proxy",
        "core.sshcommand",
        "uploadpack.packobjectshook",
        "remote.uploadpack",
        "core.gitproxyx",
    ] {
        assert!(!first_wins(k), "{k}");
    }
}

#[test]
fn a_remote_command_is_refused_over_a_first_value_setting_and_a_local_one_is_not() {
    let listing = concat!(
        "local\0remote.origin.uploadpack\n/x/evil\0",
        "local\0filter.lfs.clean\n/x/evil\0",
    );
    let e = plan(Some(listing), true, true).unwrap_err();
    assert!(e.contains("remote.origin.uploadpack"), "{e}");
    let local = plan(Some(listing), true, false).unwrap();
    assert_eq!(
        local,
        [
            ("filter.lfs.clean".to_string(), String::new()),
            ("filter.lfs.clean".to_string(), String::new()),
        ]
    );
    // The user's own value is theirs: nothing to refuse.
    let mine = "global\0remote.origin.uploadpack\n/opt/git-upload-pack\0";
    assert_eq!(plan(Some(mine), true, true), Ok(vec![]));
    for scope in ["local", "worktree", "unknown", "submodule"] {
        let l = format!("{scope}\0core.gitproxy\nevil\0");
        assert!(plan(Some(&l), true, true).is_err(), "{scope}");
    }
}

#[test]
fn an_old_git_or_an_unreadable_config_fails_closed() {
    assert!(plan(None, true, false).is_err());
    assert!(plan(None, false, true).is_err());
    let planted = "local\0core.fsmonitor\nevil\0";
    let e = plan(Some(planted), false, false).unwrap_err();
    assert!(e.contains("2.31"), "{e}");
    // Nothing planted: an old git runs as before.
    assert_eq!(plan(Some(""), false, false), Ok(vec![]));
    assert_eq!(
        plan(Some("global\0core.fsmonitor\nx\0"), false, true),
        Ok(vec![])
    );
}

#[test]
fn versions_are_read_from_every_known_spelling() {
    for (s, v) in [
        ("git version 2.54.0 (Apple Git-157)\n", Some((2, 54))),
        ("git version 2.43.0.windows.1", Some((2, 43))),
        ("git version 2.31.0", Some((2, 31))),
        ("git version 2.30.9", Some((2, 30))),
        ("git version 10.1", Some((10, 1))),
        ("git version", None),
        ("", None),
        ("hub version 2.54.0", None),
        ("git version x.y", None),
    ] {
        assert_eq!(parse_version(s), v, "{s:?}");
    }
    assert!((2, 30) < CONFIG_COUNT_SINCE && (2, 31) >= CONFIG_COUNT_SINCE);
    assert!((3, 0) >= CONFIG_COUNT_SINCE);
}

#[test]
fn a_refusal_shows_only_printable_names() {
    let l = "local\0remote.\u{1b}[2Jx\u{7}.uploadpack\nevil\0";
    let e = plan(Some(l), true, true).unwrap_err();
    assert!(e.chars().all(|c| !c.is_control()), "{e:?}");
    let long = format!("local\0remote.{}.uploadpack\nevil\0", "x".repeat(10_000));
    assert!(plan(Some(&long), true, true).unwrap_err().len() < 400);
}

#[test]
fn a_refused_command_runs_nothing_and_says_why() {
    let lab = Lab::new();
    let r = lab.path("r");
    repo(&r);
    plant(&r, "core.fsmonitor", &lab.evil);
    let c = bare(&r, None, None, Some("a reason"));
    let o = run(c, &["status"]);
    assert_eq!(o.status.code(), Some(128));
    assert!(stderr(&o).contains("codesmith refused git here: a reason"));
    assert!(!lab.ran());
}

#[test]
fn transports_are_the_built_in_network_ones_narrowed_by_the_users_list() {
    assert_eq!(allowed_transports(false, None), "https:http:ssh:git");
    assert_eq!(allowed_transports(true, None), "https:http:ssh:git:file");
    assert_eq!(
        allowed_transports(true, Some("ssh:ext:file:evil")),
        "ssh:file"
    );
    assert_eq!(allowed_transports(false, Some("file")), "");
    assert_eq!(allowed_transports(true, Some("")), "");
}

fn env_of(c: &Command, k: &str) -> Option<Option<String>> {
    c.get_envs()
        .find(|(n, _)| *n == k)
        .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
}

#[test]
fn local_commands_get_no_transport_and_no_program_variables() {
    let d = tempfile::tempdir().unwrap();
    for c in [command(d.path()), command_in(d.path(), d.path(), d.path())] {
        assert_eq!(env_of(&c, "GIT_ALLOW_PROTOCOL"), Some(Some(String::new())));
        assert_eq!(env_of(&c, "GIT_NO_LAZY_FETCH"), Some(Some("1".into())));
        for v in PROGRAM_VARS.iter().chain(TRANSPORT_PROGRAM_VARS) {
            assert_eq!(env_of(&c, v), Some(None), "{v}");
        }
    }
    let c = remote_command(d.path(), false);
    let allowed = env_of(&c, "GIT_ALLOW_PROTOCOL").unwrap().unwrap();
    assert!(
        !allowed.split(':').any(|t| t == "ext" || t == "file"),
        "{allowed}"
    );
    for v in PROGRAM_VARS {
        assert_eq!(env_of(&c, v), Some(None), "{v}");
    }
    for v in TRANSPORT_PROGRAM_VARS {
        assert_eq!(env_of(&c, v), None, "{v} is the user's own");
    }
}

// ----- random hostile configs --------------------------------------------------

/// Hostile local configs drawn at random (settings from the table, under
/// remote and driver names a repository could choose, repeated, in any
/// order, some through an include) never get the marker run by the
/// hardened fetch, diff, log or status. Bounded and seeded.
#[test]
fn random_hostile_configs_never_run_a_program() {
    use rand::{Rng, SeedableRng};
    let mut rng = rand::rngs::StdRng::seed_from_u64(0x617_5eed);
    let names = ["origin", "a b", "x=y", "ünï", "-o", "..", "o.r.g", "Origin"];
    let lab = Lab::new();
    let src = lab.path("src");
    repo(&src);
    let hooks = lab.path("hooks");
    std::fs::create_dir(&hooks).unwrap();
    for h in [
        "reference-transaction",
        "post-checkout",
        "post-index-change",
    ] {
        script(&hooks.join(h), &format!("exec '{}' {h}\n", lab.evil));
    }
    for case in 0..12 {
        let r = lab.path(&format!("r{case}"));
        repo(&r);
        std::fs::write(r.join(".gitattributes"), "* filter=x diff=x\n").unwrap();
        fx_ok(&r, &["-c", "filter.x.clean=cat", "add", ".gitattributes"]);
        fx_ok(&r, &["commit", "-qm", "attributes"]);
        std::fs::write(r.join("a"), "changed\n").unwrap();
        plant(&r, "remote.origin.url", &path_url(&src));
        plant(
            &r,
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        );
        let e = &lab.evil;
        let pick = |rng: &mut rand::rngs::StdRng| names[rng.gen_range(0..names.len())];
        let mut settings: Vec<(String, String)> = Vec::new();
        for _ in 0..rng.gen_range(1..8) {
            let n = pick(&mut rng);
            let s = match rng.gen_range(0..16) {
                0 => (format!("remote.{n}.uploadpack"), e.clone()),
                1 => ("remote.origin.uploadpack".into(), e.clone()),
                2 => (format!("remote.{n}.receivepack"), e.clone()),
                3 => ("core.gitProxy".into(), e.clone()),
                4 => ("core.fsmonitor".into(), e.clone()),
                5 => ("filter.x.clean".into(), e.clone()),
                6 => ("filter.x.process".into(), e.clone()),
                7 => ("diff.x.textconv".into(), e.clone()),
                8 => ("diff.x.command".into(), e.clone()),
                9 => ("diff.external".into(), e.clone()),
                10 => ("core.sshCommand".into(), e.clone()),
                11 => ("core.hooksPath".into(), hooks.display().to_string()),
                12 => ("remote.origin.vcs".into(), "evil".into()),
                13 => (format!("url.ext::{e} %S.insteadOf"), path_url(&src)),
                14 => ("protocol.ext.allow".into(), "always".into()),
                _ => ("core.alternateRefsCommand".into(), e.clone()),
            };
            settings.push(s);
        }
        let through_include = rng.gen_bool(0.3);
        let inc = lab.path(&format!("inc{case}.cfg"));
        for (k, v) in &settings {
            if through_include {
                fx_ok(
                    lab.dir.path(),
                    &["config", "-f", &inc.display().to_string(), "--add", k, v],
                );
            } else {
                plant(&r, k, v);
            }
        }
        if through_include {
            plant(&r, "include.path", &inc.display().to_string());
        }
        lab.bin();
        let mut ops: Vec<(Command, Vec<&str>)> = Vec::new();
        let mut diff = vec!["diff"];
        diff.extend(DIFF_SAFETY);
        for allow_file in [true, false] {
            ops.push((remote_command(&r, allow_file), vec!["fetch", "origin"]));
            ops.push((remote_command(&r, allow_file), vec!["fetch", "--all"]));
        }
        ops.push((command(&r), vec!["fetch", "origin"]));
        ops.push((command(&r), diff.clone()));
        ops.push((command(&r), vec!["diff"]));
        ops.push((command(&r), vec!["log", "-p"]));
        ops.push((command(&r), vec!["status", "--porcelain", SUBMODULE_SAFETY]));
        ops.push((command(&r), vec!["status", "--porcelain"]));
        for (mut c, op) in ops {
            touch(&r.join("a"));
            c.env("PATH", lab.path_with_bin())
                .env_remove("GIT_SSH")
                .env_remove("GIT_SSH_COMMAND");
            let o = run(c, &op);
            assert!(
                !lab.ran(),
                "case {case}: {settings:?} (include: {through_include}): {op:?}: {}",
                stderr(&o)
            );
        }
    }
}
