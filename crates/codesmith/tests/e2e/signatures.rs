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
        .find(|l| l.contains("warning:") && l.contains("signed like"))
        .unwrap_or_else(|| panic!("no warning:\n{}", out.both()));
    assert!(line.contains(&format!("SSH: {}", &id[..7])), "{line}");
    assert!(
        line.contains("(GPG)") && line.contains("(at main)"),
        "{line}"
    );

    // A JSON event, before `done`.
    let at = ev
        .iter()
        .position(|v| v["type"] == "warning")
        .unwrap_or_else(|| panic!("no warning event:\n{}", out.both()));
    let w = &ev[at];
    assert_eq!(w["kind"], "signature_mismatch");
    assert_eq!(w["baseline"], "gpg");
    assert_eq!(w["commits"], json!([{"id": id, "signature": "ssh"}]));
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
        out.stderr.contains("warning:") && out.stderr.contains("signed like"),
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
    assert!(!out.stderr.contains("signed like"), "{}", out.both());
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
    assert!(on.stderr.contains("signed like"), "{}", on.both());
    assert!(!off.stderr.contains("signed like"), "{}", off.both());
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
    assert_eq!(w["commits"], json!([{"id": id, "signature": "ssh"}]));
    assert_eq!(w["baseline"], "gpg");
}
