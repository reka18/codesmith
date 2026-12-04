//! `telchar __agent NAME` (D101): a headless agent saved in the test
//! world's data folder, run the way its login service runs it, against a
//! scripted model. On the local bus under its name (even with
//! `TELCHAR_BUS=0`), it serves a request from an interactive session,
//! serves one from a phone-started background session,
//! and refuses one from a headless or run session, saying why. Nothing here
//! touches launchd, systemd or the real home.

use crate::harness::Env;
use crate::headless::member;
use crate::model::{Model, Reply, Script, M};
use serde_json::json;
use std::time::{Duration, Instant};
use telchar::core::agents::{self, Answers, Mode, UserSetup};
use telchar::core::bus::{self, SessionKind};

const T: Duration = Duration::from_secs(30);

async fn ask(b: &bus::Bus, body: &str) -> String {
    crate::headless::request(b, "worker", body).await
}

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_serves_foreground_sessions_and_refuses_the_rest() {
    let e = Env::new();
    let m = Model::start(Script::new().titled("Worker").always(
        "status",
        M::prompt("What's the status?"),
        Reply::text("All green."),
    ))
    .await;
    e.config(&m.url, json!({"bus": false}));
    // Saved as the wizard will save it, from the user's own config.
    let root = e.data.join("telchar/agents");
    let text = std::fs::read_to_string(e.config_dir.join("telchar.json")).unwrap();
    let user = UserSetup::from_config_text(&text, &e.config_dir, vec![e.home.clone()]);
    let mut a = Answers::new("worker");
    a.provider = Some("fake".into());
    a.model = Some("m".into());
    a.path = Some(std::env::var("PATH").unwrap_or_default());
    let layout = agents::save(&root, &a, Mode::New, &user).unwrap();

    let mut c = e.command(&["__agent", "worker"]);
    // Turned off for the user and on tailbus: the agent is on the local
    // bus anyway, and never on tailbus.
    c.env("TELCHAR_BUS", "0")
        .env("TAILBUS_AGENT", "should-be-cleared");
    let mut child = c.spawn().unwrap();
    let pid = child.id().unwrap() as i32;

    let fg = member(&e, "ses_fg", Some(SessionKind::Interactive)).await;
    let start = Instant::now();
    loop {
        let peers = fg.peers().await.unwrap_or_default();
        if let Some(p) = peers.iter().find(|p| p.name == "worker") {
            assert_eq!(p.kind, Some(SessionKind::Headless));
            break;
        }
        if start.elapsed() > T || child.try_wait().unwrap().is_some() {
            unsafe { kill(pid, 15) };
            let out = crate::harness::finish(child).await;
            panic!("the agent never joined the bus:\n{}", out.both());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(ask(&fg, "What's the status?").await, "All green.");
    // A background session the phone started is a foreground one too.
    let bg = member(&e, "ses_bg", Some(SessionKind::Background)).await;
    assert_eq!(ask(&bg, "What's the status?").await, "All green.");

    for (id, kind, what) in [
        ("ses_hl", Some(SessionKind::Headless), "a headless session"),
        ("ses_run", Some(SessionKind::Run), "a run session"),
        (
            "ses_old",
            None,
            "not a session that says it's a foreground one",
        ),
    ] {
        let b = member(&e, id, kind).await;
        let r = ask(&b, "What's the status?").await;
        assert!(r.starts_with("Refused:"), "{id}: {r}");
        assert!(
            r.contains("only your foreground Telchar sessions"),
            "{id}: {r}"
        );
        assert!(r.contains(what), "{id}: {r}");
    }

    unsafe { kill(pid, 15) };
    let out = crate::harness::finish(child).await;
    // Its session ran under its own HOME, in its workspace.
    assert!(
        out.stderr
            .contains(&format!("in {}", layout.workspace().display())),
        "{}",
        out.both()
    );
    assert!(
        out.stderr.contains("--headless --name worker -m fake/m"),
        "{}",
        out.both()
    );
    assert!(
        out.stderr.contains("refused a request from ses-run (run)"),
        "{}",
        out.both()
    );
    assert!(
        layout.home().join(".local/share/telchar").is_dir(),
        "its sessions are in its own home"
    );
    // The model saw only the foreground request.
    assert_eq!(m.by("status").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_agent_fails_with_a_reason() {
    let e = Env::new();
    let out = e.run(&["__agent", "nobody"]).await;
    assert_eq!(out.code, Some(1), "{}", out.both());
    assert!(
        out.stderr.contains("no agent called nobody"),
        "{}",
        out.both()
    );
    let out = e.run(&["__agent", "../etc"]).await;
    assert_eq!(out.code, Some(1));
    assert!(out.stderr.contains("can't name an agent"), "{}", out.both());
}

/// `telchar headless` needs a terminal: with none it says so, exit 2,
/// and writes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn telchar_headless_without_a_terminal_exits_with_two() {
    let e = Env::new();
    for args in [&["headless"][..], &["headless", "worker"][..]] {
        let out = e.run(args).await;
        assert_eq!(out.code, Some(2), "{args:?}: {}", out.both());
        assert!(
            out.stderr.contains("run it from one"),
            "{args:?}: {}",
            out.both()
        );
    }
    assert!(!e.data.join("telchar/agents").exists());
}

/// The wizard's test request, sent the way the wizard sends it (as the
/// user's foreground session at the terminal), is answered by an agent run
/// as its service runs it.
#[tokio::test(flavor = "multi_thread")]
async fn the_wizards_test_request_is_answered() {
    let e = Env::new();
    let m = Model::start(Script::new().titled("Worker").always(
        "ready",
        M::prompt("This is a test from `telchar headless`"),
        Reply::text("Ready when you are."),
    ))
    .await;
    e.config(&m.url, json!({}));
    let root = e.data.join("telchar/agents");
    let text = std::fs::read_to_string(e.config_dir.join("telchar.json")).unwrap();
    let user = UserSetup::from_config_text(&text, &e.config_dir, vec![e.home.clone()]);
    let mut a = Answers::new("worker");
    a.provider = Some("fake".into());
    a.model = Some("m".into());
    a.path = Some(std::env::var("PATH").unwrap_or_default());
    agents::save(&root, &a, Mode::New, &user).unwrap();
    let child = e.command(&["__agent", "worker"]).spawn().unwrap();
    let pid = child.id().unwrap() as i32;
    // A session on the bus first, so the broker runs in the world's bus
    // folder (the test request never starts one there).
    let _fg = member(&e, "ses_fg", Some(SessionKind::Interactive)).await;
    let r = agents::try_request("worker", agents::TRY_BODY, Some(e.root.join("bus")), T, T).await;
    unsafe { kill(pid, 15) };
    let out = crate::harness::finish(child).await;
    assert_eq!(r.as_deref(), Ok("Ready when you are."), "{}", out.both());
    // An agent that isn't there: a plain failure, soon.
    let start = Instant::now();
    let r = agents::try_request(
        "nobody",
        agents::TRY_BODY,
        Some(e.root.join("bus")),
        Duration::from_secs(1),
        Duration::from_secs(1),
    )
    .await;
    let err = r.unwrap_err();
    assert!(err.contains("didn't come on the local bus"), "{err}");
    assert!(start.elapsed() < T);
}
