//! `telchar --headless` (D91): one long-lived session on tailbus, run the
//! way tailbus's service runs it, against a fake `tailbus mcp` and a
//! scripted model. Requests are answered; SIGTERM stops it; a restart
//! continues the same session.

use crate::harness::{finish, python, Env};
use crate::model::{Model, Reply, Script, M};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Bus {
    log: PathBuf,
    inbox: PathBuf,
    bin: PathBuf,
}

/// A fake tailbus binary in the world's root: the fixture, logging to
/// `tailbus.log`, with messages from `inbox.json`.
fn fake_tailbus(e: &Env, py: &str) -> Bus {
    let fixture = format!(
        "{}/../telchar-core/tests/fixtures/tailbus_mcp.py",
        env!("CARGO_MANIFEST_DIR")
    );
    let (log, inbox, bin) = (
        e.root.join("tailbus.log"),
        e.root.join("inbox.json"),
        e.root.join("tailbus"),
    );
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\nFAKE_TAILBUS_LOG='{}' FAKE_TAILBUS_INBOX='{}' exec {py} {fixture} \"$@\"\n",
            log.display(),
            inbox.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    Bus { log, inbox, bin }
}

impl Bus {
    fn calls(&self, tool: &str) -> Vec<Value> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|e| e["call"] == tool)
            .map(|e| e["args"].clone())
            .collect()
    }

    fn started(&self) -> Vec<Value> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter_map(|e| e.get("started").cloned())
            .collect()
    }

    fn request(&self, id: &str, body: &str) {
        std::fs::write(
            &self.inbox,
            json!([{"id": id, "kind": "request", "from": "crucible@m", "to": "api@m",
                    "body": body, "expects_reply": true, "created_at": 1, "owner": null}])
            .to_string(),
        )
        .unwrap();
    }

    async fn until_sent(&self, n: usize) -> Vec<Value> {
        let start = Instant::now();
        loop {
            let sent = self.calls("msg_send");
            if sent.len() >= n {
                return sent;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "no answer: {}",
                std::fs::read_to_string(&self.log).unwrap_or_default()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

fn headless(e: &Env, b: &Bus, name: &str) -> tokio::process::Command {
    let mut c = e.command(&["--headless"]);
    c.env("TAILBUS_AGENT", name).env("TAILBUS_BIN", &b.bin);
    c
}

fn terminate(child: &tokio::process::Child) {
    let pid = child.id().unwrap() as i32;
    unsafe { kill(pid, 15) };
}

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

#[tokio::test(flavor = "multi_thread")]
async fn headless_answers_requests_stops_on_sigterm_and_continues_after_a_restart() {
    let Some(py) = python() else { return };
    let e = Env::new();
    let m = Model::start(
        Script::new()
            .titled("Headless")
            .always(
                "first",
                M::prompt("What's the status?"),
                Reply::text("All green."),
            )
            .always("second", M::prompt("And now?"), Reply::text("Still green.")),
    )
    .await;
    e.config(&m.url, json!({}));
    let b = fake_tailbus(&e, py);

    b.request("01A", "What's the status?");
    let child = headless(&e, &b, "api").spawn().unwrap();
    let sent = b.until_sent(1).await;
    assert_eq!(
        sent[0],
        json!({"to": "crucible@m", "body": "All green.", "reply_to": "01A"})
    );
    // Started as tailbus's server for the name, with the model.
    let st = &b.started()[0];
    assert_eq!(st["TAILBUS_AGENT"], "api");
    assert_eq!(st["TAILBUS_MODEL"], "fake/m");
    assert_eq!(
        st["TAILBUS_BILLING"], "none",
        "a model on this machine is billed to no one"
    );
    terminate(&child);
    let out = finish(child).await;
    assert_eq!(out.code, Some(0), "{}", out.both());
    assert!(out.stderr.contains("started as api"), "{}", out.stderr);
    assert!(out.stderr.contains("stopped"), "{}", out.stderr);
    assert!(
        out.stdout.is_empty(),
        "prints nothing on stdout: {}",
        out.stdout
    );
    let first = out
        .stderr
        .split("(session ")
        .nth(1)
        .and_then(|r| r.split(',').next())
        .unwrap()
        .to_string();

    // A restart continues the same session: its history carries over.
    b.request("01B", "And now?");
    let child = headless(&e, &b, "api").spawn().unwrap();
    let sent = b.until_sent(2).await;
    assert_eq!(sent[1]["body"], "Still green.");
    terminate(&child);
    let out = finish(child).await;
    assert_eq!(out.code, Some(0), "{}", out.both());
    assert!(
        out.stderr
            .contains(&format!("continuing as api in {}", e.project.display()))
            && out.stderr.contains(&format!("(session {first},")),
        "{}",
        out.stderr
    );
    let users = crate::harness::user_texts(&e.history(&first));
    assert!(
        users.iter().any(|u| u.contains("What's the status?")),
        "{users:?}"
    );
    assert!(users.iter().any(|u| u.contains("And now?")), "{users:?}");

    // Another name is another session.
    b.request("01C", "What's the status?");
    let child = headless(&e, &b, "other").spawn().unwrap();
    b.until_sent(3).await;
    terminate(&child);
    let out = finish(child).await;
    assert!(out.stderr.contains("started as other"), "{}", out.stderr);
    assert!(!out.stderr.contains(&first), "{}", out.stderr);
}

#[tokio::test(flavor = "multi_thread")]
async fn headless_needs_a_tailbus_name() {
    let e = Env::new();
    let m = Model::start(Script::new()).await;
    e.config(&m.url, json!({}));
    let out = e.run(&["--headless"]).await;
    assert_ne!(out.code, Some(0));
    assert!(
        out.stderr.contains("tailbus @NAME telchar --headless"),
        "{}",
        out.both()
    );
    // A name tailbus wouldn't take is named.
    let mut c = e.command(&["--headless"]);
    c.env("TAILBUS_AGENT", "Not A Name");
    let out = finish(c.spawn().unwrap()).await;
    assert_ne!(out.code, Some(0));
    assert!(out.stderr.contains("Not A Name"), "{}", out.both());
    // Turned off in config: there's nothing to run.
    e.config(&m.url, json!({"tailbus": false}));
    let mut c = e.command(&["--headless"]);
    c.env("TAILBUS_AGENT", "api");
    let out = finish(c.spawn().unwrap()).await;
    assert_ne!(out.code, Some(0));
    // And it's no interactive flag's partner.
    let out = e.run(&["--headless", "--auto"]).await;
    assert_ne!(out.code, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_permission_that_would_ask_is_refused_headless() {
    let Some(py) = python() else { return };
    let e = Env::new();
    let outside = e.root.join("outside.txt");
    std::fs::write(&outside, "secret").unwrap();
    let m = Model::start(
        Script::new()
            .titled("Headless")
            .then(
                "read",
                M::prompt("Read it"),
                Reply::call("read", json!({"path": outside.display().to_string()})),
            )
            .always("after", M::step(1), Reply::text("Couldn't read it.")),
    )
    .await;
    e.config(&m.url, json!({}));
    let b = fake_tailbus(&e, py);
    b.request("01A", "Read it");
    let child = headless(&e, &b, "api").spawn().unwrap();
    let sent = b.until_sent(1).await;
    assert_eq!(sent[0]["body"], "Couldn't read it.");
    terminate(&child);
    finish(child).await;
    let results: Vec<String> = m
        .seen()
        .iter()
        .flat_map(|s| crate::model::results(&s.body))
        .collect();
    assert!(
        results.iter().any(|r| r.contains("headless agent")),
        "{results:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn headless_is_on_the_local_bus_under_its_tailbus_name() {
    let Some(py) = python() else { return };
    let e = Env::new();
    let m = Model::start(Script::new().titled("Headless").always(
        "local",
        M::prompt("Local question"),
        Reply::text("Local answer."),
    ))
    .await;
    e.config(&m.url, json!({}));
    let b = fake_tailbus(&e, py);
    let child = headless(&e, &b, "api").spawn().unwrap();
    // Once it has joined, a local session reaches it as `api`.
    let start = Instant::now();
    let out = loop {
        // `bus relay` starts the broker in the account's real home (what
        // a bridge needs) unless TELCHAR_RELAY_HOME names another: never
        // the real one in a test.
        let mut c = e.command(&[
            "bus",
            "relay",
            "--to",
            "api",
            "--from",
            "tester",
            "--timeout",
            "20",
        ]);
        c.env("TELCHAR_RELAY_HOME", &e.home)
            .stdin(std::process::Stdio::piped());
        let mut relay = c.spawn().unwrap();
        {
            use tokio::io::AsyncWriteExt;
            let mut stdin = relay.stdin.take().unwrap();
            stdin.write_all(b"Local question").await.unwrap();
        }
        let out = finish(relay).await;
        if out.code == Some(0) || start.elapsed() > Duration::from_secs(20) {
            break out;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    if out.code != Some(0) {
        terminate(&child);
        let agent = finish(child).await;
        panic!("relay: {}\nheadless: {}", out.both(), agent.both());
    }
    assert!(out.stdout.contains("Local answer."), "{}", out.both());
    terminate(&child);
    let out = finish(child).await;
    assert_eq!(out.code, Some(0), "{}", out.both());
    assert!(out.stderr.contains("local request"), "{}", out.stderr);
}
