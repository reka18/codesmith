//! `codesmith run`'s signature check (D72): the agent commits through the
//! shell tool with an SSH signature in a repository whose recent commits
//! are GPG-signed, and the run says so on stderr, as a JSON event and in
//! the usage log, with its exit code unchanged. The signatures are dummy
//! armour in hand-written commit objects; nothing verifies them.

use crate::harness::{finish, Env};
use crate::model::{Model, Reply, Script, M};
use crate::need_git;
use serde_json::{json, Value};

/// Give the project a history of four GPG-signed commits (dummy armour)
/// by the test's git identity, dated well before the run.
fn gpg_history(e: &Env) {
    gpg_history_by(e, "tester@example.com");
}

/// [`gpg_history`] committed by `email`.
fn gpg_history_by(e: &Env, email: &str) {
    let tree = e.git(&["write-tree"]);
    for i in 0..4 {
        let parent = e.git(&["rev-parse", "HEAD"]);
        let t = 1_700_000_000 + i;
        let text = format!(
            "tree {tree}\nparent {parent}\nauthor Tester <{email}> {t} +0000\n\
             committer Tester <{email}> {t} +0000\n\
             gpgsig -----BEGIN PGP SIGNATURE-----\n \n iQEzBAABCAAd\n -----END PGP SIGNATURE-----\n\n\
             history {i}\n"
        );
        let file = e.root.join(format!("commit-{i}.txt"));
        std::fs::write(&file, text).unwrap();
        let id = e.git(&["hash-object", "-t", "commit", "-w", file.to_str().unwrap()]);
        e.git(&["update-ref", "HEAD", &id]);
    }
}

/// What the agent runs: an SSH-signed commit on `HEAD`, its id printed.
const SSH_COMMIT: &str = r#"t=$(git write-tree) && p=$(git rev-parse HEAD) && now=$(date +%s) && id=$(printf 'tree %s\nparent %s\nauthor Tester <tester@example.com> %s +0000\ncommitter Tester <tester@example.com> %s +0000\ngpgsig -----BEGIN SSH SIGNATURE-----\n U1NIU0lHAAAAAQ==\n -----END SSH SIGNATURE-----\n\nagent work\n' "$t" "$p" "$now" "$now" | git hash-object -t commit -w --stdin) && git update-ref HEAD "$id" && echo "made $id""#;

fn script() -> Script {
    Script::new()
        .then(
            "commit",
            M::prompt("commit it").and(M::step(0)),
            Reply::call(
                "shell",
                json!({"command": SSH_COMMIT, "description": "Commit"}),
            ),
        )
        .then(
            "answer",
            M::prompt("commit it").and(M::step(1)),
            Reply::text("Committed."),
        )
}

fn log_lines(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_differently_signed_commit_is_reported_everywhere() {
    need_git!();
    let e = Env::new();
    gpg_history(&e);
    let m = Model::start(script()).await;
    e.config(&m.url, json!({}));
    let log = e.root.join("usage/usage.jsonl");
    let out = e
        .run(&[
            "run",
            "--auto",
            "--format",
            "json",
            "--usage-log",
            log.to_str().unwrap(),
            "commit it",
        ])
        .await;
    // The exit code is the run's own.
    out.ok();
    let id = e.git(&["rev-parse", "HEAD"]);
    let ev = out.events();
    let result = ev
        .iter()
        .find(|v| v["type"] == "tool_result")
        .unwrap_or_else(|| panic!("{}", out.both()));
    assert!(
        result["output"].as_str().unwrap().contains(&id),
        "the agent made the commit: {}",
        out.both()
    );

    // stderr, in the JSON format too.
    let line = out
        .stderr
        .lines()
        .find(|l| l.contains("warning:") && l.contains("signed as expected"))
        .unwrap_or_else(|| panic!("no warning:\n{}", out.both()));
    assert!(line.contains(&format!("SSH: {}", &id[..7])), "{line}");
    assert!(
        line.contains("your recent commits in this repository are signed with GPG.")
            && line.contains("(at main)."),
        "{line}"
    );

    // A JSON event, before `done`.
    let at = ev
        .iter()
        .position(|v| v["type"] == "warning")
        .unwrap_or_else(|| panic!("no warning event:\n{}", out.both()));
    let w = &ev[at];
    assert_eq!(w["kind"], "signature_mismatch");
    assert_eq!(w["expected_kind"], "gpg");
    assert_eq!(w["source"], "history");
    assert_eq!(w["expected_key"], Value::Null);
    assert_eq!(
        w["commits"],
        json!([{"id": id, "signature": "ssh", "key": null, "reason": "kind"}])
    );
    assert_eq!(w["config_changed"], false);
    assert_eq!(w["refs"], json!(["refs/heads/main"]));
    assert_eq!(w["capped"], false);
    let done = ev.iter().position(|v| v["type"] == "done").unwrap();
    assert!(at < done);
    let sid = out.done()["session"].as_str().unwrap().to_string();

    // The usage log, for a bridge that drops stderr.
    let lines = log_lines(&log);
    let warn: Vec<&Value> = lines.iter().filter(|l| l["type"] == "warning").collect();
    assert_eq!(warn.len(), 1, "{lines:?}");
    assert_eq!(warn[0]["kind"], "signature_mismatch");
    assert_eq!(warn[0]["session"], sid.as_str());
    assert_eq!(warn[0]["commits"][0]["id"], id.as_str());
    assert!(warn[0]["time"].is_string());
    // The step lines are as they were.
    assert_eq!(lines.iter().filter(|l| l["type"] == "step").count(), 2);
}

/// The default format with `--output final`: stdout is the answer alone,
/// and the warning is on stderr.
#[tokio::test(flavor = "multi_thread")]
async fn the_answer_stays_alone_on_stdout() {
    need_git!();
    let e = Env::new();
    gpg_history(&e);
    let m = Model::start(script()).await;
    e.config(&m.url, json!({}));
    let log = e.root.join("usage.jsonl");
    let out = e
        .run(&[
            "run",
            "--auto",
            "--output",
            "final",
            "--usage-log",
            log.to_str().unwrap(),
            "commit it",
        ])
        .await;
    out.ok();
    assert_eq!(out.stdout.trim(), "Committed.");
    assert!(
        out.stderr.contains("warning:") && out.stderr.contains("signed as expected"),
        "{}",
        out.both()
    );
    assert_eq!(
        log_lines(&log)
            .iter()
            .filter(|l| l["type"] == "warning")
            .count(),
        1
    );
}

/// `"signature_warning": false` turns the check off.
#[tokio::test(flavor = "multi_thread")]
async fn the_setting_turns_it_off() {
    need_git!();
    let e = Env::new();
    gpg_history(&e);
    let m = Model::start(script()).await;
    e.config(&m.url, json!({"signature_warning": false}));
    let log = e.root.join("usage.jsonl");
    let out = e
        .run(&[
            "run",
            "--auto",
            "--format",
            "json",
            "--usage-log",
            log.to_str().unwrap(),
            "commit it",
        ])
        .await;
    out.ok();
    assert!(out.stdout.contains("made "), "{}", out.both());
    assert!(!out.stderr.contains("signed as expected"), "{}", out.both());
    assert!(!out.events().iter().any(|v| v["type"] == "warning"));
    assert!(!log_lines(&log).iter().any(|l| l["type"] == "warning"));
}

/// The commit, then the model fails: a failed run.
fn failing_script() -> Script {
    Script::new()
        .then(
            "commit",
            M::prompt("commit it").and(M::step(0)),
            Reply::call(
                "shell",
                json!({"command": SSH_COMMIT, "description": "Commit"}),
            ),
        )
        .then(
            "fail",
            M::prompt("commit it").and(M::step(1)),
            Reply::status(400, r#"{"error": {"message": "bad request"}}"#),
        )
}

/// A run whose model fails after the commit exits as the same run without
/// the check does, and still warns.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_run_keeps_its_exit_code() {
    need_git!();
    let args = [
        "run",
        "--auto",
        "--title",
        "t",
        "--format",
        "json",
        "commit it",
    ];
    let mut outs = Vec::new();
    for setting in [true, false] {
        let e = Env::new();
        gpg_history(&e);
        let m = Model::start(failing_script()).await;
        e.config(&m.url, json!({"signature_warning": setting}));
        outs.push(e.run(&args).await);
        m.assert_done();
    }
    let (on, off) = (&outs[0], &outs[1]);
    assert_ne!(on.code, Some(0), "{}", on.both());
    assert_eq!(on.code, off.code, "{}\n{}", on.both(), off.both());
    assert!(on.stderr.contains("signed as expected"), "{}", on.both());
    assert!(!off.stderr.contains("signed as expected"), "{}", off.both());
}

/// What the agent runs when its identity comes from git's environment: an
/// SSH-signed commit whose author and committer are what its git says.
const SSH_COMMIT_AS_GIT_SAYS: &str = r#"t=$(git write-tree) && p=$(git rev-parse HEAD) && id=$(printf 'tree %s\nparent %s\nauthor %s\ncommitter %s\ngpgsig -----BEGIN SSH SIGNATURE-----\n U1NIU0lHAAAAAQ==\n -----END SSH SIGNATURE-----\n\nagent work\n' "$t" "$p" "$(git var GIT_AUTHOR_IDENT)" "$(git var GIT_COMMITTER_IDENT)" | git hash-object -t commit -w --stdin) && git update-ref HEAD "$id" && echo "made $id" && git cat-file commit "$id" | grep '^committer'"#;

/// A harness that sets the worker's identity in `GIT_CONFIG_COUNT` (as the
/// incident's did): the repository's own `user.email` is another, and the
/// agent's commands commit as the one in the environment. The check counts
/// that identity as yours, though CodeSmith's own git ignores the variables.
#[tokio::test(flavor = "multi_thread")]
async fn an_identity_set_through_git_config_count_is_yours() {
    need_git!();
    let e = Env::new();
    gpg_history_by(&e, "worker@example.com");
    e.git(&["config", "user.email", "repo@example.com"]);
    let script = Script::new()
        .then(
            "commit",
            M::prompt("commit it").and(M::step(0)),
            Reply::call(
                "shell",
                json!({"command": SSH_COMMIT_AS_GIT_SAYS, "description": "Commit"}),
            ),
        )
        .then(
            "answer",
            M::prompt("commit it").and(M::step(1)),
            Reply::text("Committed."),
        );
    let m = Model::start(script).await;
    e.config(&m.url, json!({}));
    let mut c = e.command(&["run", "--auto", "--format", "json", "commit it"]);
    c.env_remove("GIT_COMMITTER_EMAIL")
        .env_remove("GIT_AUTHOR_EMAIL")
        .env("GIT_CONFIG_COUNT", "2")
        .env("GIT_CONFIG_KEY_0", "user.name")
        .env("GIT_CONFIG_VALUE_0", "Worker")
        .env("GIT_CONFIG_KEY_1", "user.email")
        .env("GIT_CONFIG_VALUE_1", "Worker@Example.com");
    let out = finish(c.spawn().unwrap()).await;
    out.ok();
    let result = out
        .events()
        .into_iter()
        .find(|v| v["type"] == "tool_result")
        .unwrap_or_else(|| panic!("{}", out.both()));
    let text = result["output"].as_str().unwrap().to_string();
    assert!(
        text.contains("<Worker@Example.com>"),
        "the agent's git used the environment's identity: {text}"
    );
    let id = e.git(&["rev-parse", "HEAD"]);
    let w = out
        .events()
        .into_iter()
        .find(|v| v["type"] == "warning")
        .unwrap_or_else(|| panic!("no warning event:\n{}", out.both()));
    assert_eq!(
        w["commits"],
        json!([{"id": id, "signature": "ssh", "key": null, "reason": "kind"}])
    );
    assert_eq!(w["expected_kind"], "gpg");
}

/// Signing turned on in the repository's config: what's expected comes
/// from it, even against a GPG history, and the warning says so.
#[tokio::test(flavor = "multi_thread")]
async fn the_config_decides_before_the_history() {
    need_git!();
    let e = Env::new();
    gpg_history(&e);
    e.git(&["config", "commit.gpgsign", "true"]);
    e.git(&["config", "gpg.format", "ssh"]);
    let m = Model::start(script()).await;
    e.config(&m.url, json!({}));
    let out = e
        .run(&["run", "--auto", "--format", "json", "commit it"])
        .await;
    out.ok();
    // The SSH commit is what the config says: no warning.
    assert!(out.stdout.contains("made "), "{}", out.both());
    assert!(
        !out.events().iter().any(|v| v["type"] == "warning"),
        "{}",
        out.both()
    );

    // With the config saying GPG, the same commit warns, from the config.
    let e = Env::new();
    gpg_history(&e);
    e.git(&["config", "commit.gpgsign", "true"]);
    let m = Model::start(script()).await;
    e.config(&m.url, json!({}));
    let out = e
        .run(&["run", "--auto", "--format", "json", "commit it"])
        .await;
    out.ok();
    let w = out
        .events()
        .into_iter()
        .find(|v| v["type"] == "warning")
        .unwrap_or_else(|| panic!("no warning event:\n{}", out.both()));
    assert_eq!(w["source"], "config");
    assert_eq!(w["expected_kind"], "gpg");
    assert!(
        w["message"]
            .as_str()
            .unwrap()
            .contains("git's config here signs with GPG"),
        "{w}"
    );
}

fn ssh_string(v: &mut Vec<u8>, s: &[u8]) {
    v.extend_from_slice(&(s.len() as u32).to_be_bytes());
    v.extend_from_slice(s);
}

/// A made-up ed25519 key's `.pub` line and an SSH signature naming it (not
/// a real signature: nothing verifies it).
fn made_up_key(seed: u8) -> (String, String) {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut blob = Vec::new();
    ssh_string(&mut blob, b"ssh-ed25519");
    ssh_string(&mut blob, &[seed; 32]);
    let mut sig = b"SSHSIG".to_vec();
    sig.extend_from_slice(&1u32.to_be_bytes());
    ssh_string(&mut sig, &blob);
    for s in [&b"git"[..], b"", b"sha512", &[1; 83]] {
        ssh_string(&mut sig, s);
    }
    let body = b64.encode(&sig);
    let mut header = "gpgsig -----BEGIN SSH SIGNATURE-----\n".to_string();
    for chunk in body.as_bytes().chunks(70) {
        header.push(' ');
        header.push_str(std::str::from_utf8(chunk).unwrap());
        header.push('\n');
    }
    header.push_str(" -----END SSH SIGNATURE-----\n");
    (format!("ssh-ed25519 {} test", b64.encode(&blob)), header)
}

/// The agent commits the object in `file` on `HEAD`.
fn commit_file_script(file: &std::path::Path) -> Script {
    let cmd = format!(
        "id=$(git hash-object -t commit -w '{}') && git update-ref HEAD \"$id\" && echo \"made $id\"",
        file.display()
    );
    Script::new()
        .then(
            "commit",
            M::prompt("commit it").and(M::step(0)),
            Reply::call("shell", json!({"command": cmd, "description": "Commit"})),
        )
        .then(
            "answer",
            M::prompt("commit it").and(M::step(1)),
            Reply::text("Committed."),
        )
}

/// A commit object on `HEAD`, dated now, with `sig` as its signature
/// header, written to a file for the agent to store.
fn signed_commit_file(e: &Env, sig: &str, name: &str) -> std::path::PathBuf {
    let tree = e.git(&["write-tree"]);
    let parent = e.git(&["rev-parse", "HEAD"]);
    let t = chrono::Utc::now().timestamp();
    let text = format!(
        "tree {tree}\nparent {parent}\nauthor Tester <tester@example.com> {t} +0000\n\
         committer Tester <tester@example.com> {t} +0000\n{sig}\n{name}\n"
    );
    let file = e.root.join(format!("{name}.txt"));
    std::fs::write(&file, text).unwrap();
    file
}

/// A key not seen before gets one notice (stderr, a JSON event, the usage
/// log) and is remembered in the data folder; the next run with it says
/// nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_key_is_named_once() {
    need_git!();
    let e = Env::new();
    e.git(&["config", "commit.gpgsign", "true"]);
    e.git(&["config", "gpg.format", "ssh"]);
    let (line, sig) = made_up_key(7);
    let want = codesmith_core::signatures::ssh_public_key(&line)
        .unwrap()
        .name();
    let log = e.root.join("usage.jsonl");
    let mut seen = Vec::new();
    for round in 0..2 {
        let file = signed_commit_file(&e, &sig, &format!("work-{round}"));
        let m = Model::start(commit_file_script(&file)).await;
        e.config(&m.url, json!({}));
        let out = e
            .run(&[
                "run",
                "--auto",
                "--format",
                "json",
                "--usage-log",
                log.to_str().unwrap(),
                "commit it",
            ])
            .await;
        out.ok();
        assert!(out.stdout.contains("made "), "{}", out.both());
        assert!(
            !out.events().iter().any(|v| v["type"] == "warning"),
            "{}",
            out.both()
        );
        seen.push(out);
    }
    let first = &seen[0];
    let n = first
        .events()
        .into_iter()
        .find(|v| v["type"] == "notice" && v["kind"] == "new_signing_key")
        .unwrap_or_else(|| panic!("no notice:\n{}", first.both()));
    assert_eq!(n["keys"][0]["key"], want.as_str());
    assert_eq!(n["remembered"], true);
    assert!(
        first
            .stderr
            .lines()
            .any(|l| l.contains("notice:") && l.contains(&want)),
        "{}",
        first.both()
    );
    let second = &seen[1];
    assert!(
        !second
            .events()
            .iter()
            .any(|v| v["kind"] == "new_signing_key"),
        "{}",
        second.both()
    );
    assert!(!second.stderr.contains(&want), "{}", second.both());
    let notices: Vec<Value> = log_lines(&log)
        .into_iter()
        .filter(|l| l["type"] == "notice")
        .collect();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0]["session"].is_string());
    // Kept in the data folder, owner-only.
    let dir = e.data.join("codesmith/signing-keys");
    let files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&files[0]).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
