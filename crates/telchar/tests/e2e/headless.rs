//! `telchar --headless` (D91): one long-lived session on tailbus, run the
//! way tailbus's service runs it, against a fake `tailbus mcp` and a
//! scripted model. Requests are answered; SIGTERM stops it; a restart
//! continues the same session.

use crate::harness::{finish, python, Env};
use crate::model::{Model, Reply, Script, M};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(crate) struct Bus {
    pub log: PathBuf,
    pub inbox: PathBuf,
    pub bin: PathBuf,
}

/// A fake tailbus binary in the world's root: the fixture, logging to
/// `tailbus.log`, with messages from `inbox.json`.
pub(crate) fn fake_tailbus(e: &Env, py: &str) -> Bus {
    fake_tailbus_asking(e, py, None)
}

/// [`fake_tailbus`], answering each ask with `on_ask` (a JSON answer, or
/// `cancel` to cancel the request instead).
fn fake_tailbus_asking(e: &Env, py: &str, on_ask: Option<&str>) -> Bus {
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
            "#!/bin/sh\n{}FAKE_TAILBUS_LOG='{}' FAKE_TAILBUS_INBOX='{}' FAKE_TAILBUS_LATER='{}' exec {py} {fixture} \"$@\"\n",
            on_ask
                .map(|a| format!("FAKE_TAILBUS_ON_ASK='{a}' "))
                .unwrap_or_default(),
            log.display(),
            inbox.display(),
            e.root.join("later.json").display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    Bus { log, inbox, bin }
}

impl Bus {
    pub(crate) fn calls(&self, tool: &str) -> Vec<Value> {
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
            json!([{"id": id, "kind": "request", "from": "helper@m", "to": "api@m",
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
    c.env("TAILBUS_AGENT", name)
        .env("TAILBUS_BIN", &b.bin)
        .env("TELCHAR_TAILBUS_ASK_MS", "3000");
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
        json!({"to": "helper@m", "body": "All green.", "reply_to": "01A"})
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

/// A model that reads `outside` (a path outside the project, so it asks)
/// for "Read it", then says it's done.
fn reader(outside: &std::path::Path) -> Script {
    Script::new()
        .titled("Headless")
        .then(
            "read",
            M::prompt("Read it"),
            Reply::call("read", json!({"path": outside.display().to_string()})),
        )
        .always("after", M::step(1), Reply::text("Read done."))
}

fn tool_results(m: &Model) -> Vec<String> {
    m.seen()
        .iter()
        .flat_map(|s| crate::model::results(&s.body))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_permission_is_asked_of_the_requests_sender_and_their_answer_holds() {
    let Some(py) = python() else { return };
    let e = Env::new();
    let outside = e.root.join("outside.txt");
    std::fs::write(&outside, "the outside text").unwrap();
    let m = Model::start(reader(&outside)).await;
    e.config(&m.url, json!({}));
    let b = fake_tailbus_asking(&e, py, Some(r#"{"reply": "once"}"#));
    b.request("01A", "Read it");
    let child = headless(&e, &b, "api").spawn().unwrap();
    let sent = b.until_sent(1).await;
    assert_eq!(sent[0]["body"], "Read done.");
    terminate(&child);
    finish(child).await;
    // The ask went to the request, as a permission with the three replies.
    let asks = b.calls("ask_send");
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0]["reply_to"], "01A");
    let p = &asks[0]["ask"]["permission"];
    assert_eq!(p["offer"], json!(["once", "session", "reject"]));
    assert!(p["resource"].as_str().unwrap().contains("outside"), "{p}");
    assert!(asks[0]["ask"]["expires_at"].as_u64().unwrap() > 0);
    // And allowed: the file was read.
    let results = tool_results(&m);
    assert!(
        results.iter().any(|r| r.contains("the outside text")),
        "{results:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_dismissed_or_unanswered_ask_refuses() {
    let Some(py) = python() else { return };
    for on_ask in [
        Some(r#"{"reply": "reject"}"#),
        Some(r#"{"dismissed": true}"#),
        None,
    ] {
        let e = Env::new();
        let outside = e.root.join("outside.txt");
        std::fs::write(&outside, "the outside text").unwrap();
        let m = Model::start(reader(&outside)).await;
        e.config(&m.url, json!({}));
        let b = fake_tailbus_asking(&e, py, on_ask);
        b.request("01A", "Read it");
        let child = headless(&e, &b, "api").spawn().unwrap();
        b.until_sent(1).await;
        terminate(&child);
        finish(child).await;
        let results = tool_results(&m);
        assert!(
            !results.iter().any(|r| r.contains("the outside text")),
            "{on_ask:?}: {results:?}"
        );
        assert_eq!(b.calls("ask_send").len(), 1, "{on_ask:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn questions_go_to_the_sender_and_come_back_as_answers() {
    let Some(py) = python() else { return };
    let e = Env::new();
    let m = Model::start(
        Script::new()
            .titled("Headless")
            .then(
                "ask",
                M::prompt("Pick a database"),
                Reply::call(
                    "question",
                    json!({"questions": [{"question": "Which database?", "header": "Database engine",
                        "options": [{"label": "Postgres", "description": "Server"}, {"label": "SQLite", "description": "File"}]}]}),
                ),
            )
            .always("after", M::step(1), Reply::text("Using it.")),
    )
    .await;
    e.config(&m.url, json!({}));
    let b = fake_tailbus_asking(&e, py, Some(r#"{"answers": [["SQLite"]]}"#));
    b.request("01A", "Pick a database");
    let child = headless(&e, &b, "api").spawn().unwrap();
    let sent = b.until_sent(1).await;
    assert_eq!(sent[0]["body"], "Using it.");
    terminate(&child);
    finish(child).await;
    let q = &b.calls("ask_send")[0]["ask"]["questions"][0];
    assert_eq!(q["question"], "Which database?");
    assert_eq!(q["header"], "Database eng");
    assert_eq!(q["options"][1]["label"], "SQLite");
    let results = tool_results(&m);
    assert!(results.iter().any(|r| r.contains("SQLite")), "{results:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_request_stops_its_turn_without_an_answer() {
    let Some(py) = python() else { return };
    let e = Env::new();
    let outside = e.root.join("outside.txt");
    std::fs::write(&outside, "x").unwrap();
    let m = Model::start(reader(&outside)).await;
    e.config(&m.url, json!({}));
    let b = fake_tailbus_asking(&e, py, Some("cancel"));
    b.request("01A", "Read it");
    let mut c = headless(&e, &b, "api");
    // Long enough that only the cancel can end the wait.
    c.env("TELCHAR_TAILBUS_ASK_MS", "60000");
    // Its log goes to a file, read as it's written: the test stops it only
    // once the cancel has been handled (a fixed wait raced it on slow CI).
    let log = e.root.join("headless.log");
    c.stderr(std::fs::File::create(&log).unwrap());
    let child = c.spawn().unwrap();
    let start = Instant::now();
    let said = || std::fs::read_to_string(&log).unwrap_or_default();
    while !said().contains("01A was cancelled by its sender") {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "never cancelled:\n{}",
            said()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!b.calls("ask_send").is_empty(), "it was waiting on an ask");
    terminate(&child);
    let out = finish(child).await;
    assert_eq!(out.code, Some(0), "{}\n{}", out.both(), said());
    assert!(
        b.calls("msg_send").is_empty(),
        "no answer: {:?}",
        b.calls("msg_send")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn sigterm_gets_through_while_an_ask_waits_and_the_request_is_told() {
    let Some(py) = python() else { return };
    let e = Env::new();
    let outside = e.root.join("outside.txt");
    std::fs::write(&outside, "x").unwrap();
    let m = Model::start(reader(&outside)).await;
    e.config(&m.url, json!({}));
    let b = fake_tailbus_asking(&e, py, None);
    b.request("01A", "Read it");
    let mut c = headless(&e, &b, "api");
    c.env("TELCHAR_TAILBUS_ASK_MS", "60000");
    let child = c.spawn().unwrap();
    let start = Instant::now();
    while b.calls("ask_send").is_empty() {
        assert!(start.elapsed() < Duration::from_secs(30), "no ask");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let asked = Instant::now();
    terminate(&child);
    let out = finish(child).await;
    assert!(
        asked.elapsed() < Duration::from_secs(20),
        "waited out the ask"
    );
    assert_eq!(out.code, Some(0), "{}", out.both());
    let sent = b.calls("msg_send");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["reply_to"], "01A");
    assert!(
        sent[0]["body"].as_str().unwrap().contains("shut down"),
        "{sent:?}"
    );
}
