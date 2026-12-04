//! `telchar --headless --name NAME` (D91, D101): one long-lived session on
//! the local bus, run the way a `telchar headless` agent's service runs it,
//! against a scripted model. Other sessions reach it by its name; it never
//! joins tailbus, even with `TAILBUS_AGENT` set (a fake `tailbus mcp`
//! records any start); SIGTERM stops it; a restart continues the same
//! session. `fake_tailbus` also serves the interactive tests in
//! `tailbus_ui`.

use crate::harness::{finish, python, Env, Out};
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
            "#!/bin/sh\nFAKE_TAILBUS_LOG='{}' FAKE_TAILBUS_INBOX='{}' FAKE_TAILBUS_LATER='{}' exec {py} {fixture} \"$@\"\n",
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
}

/// A headless agent named `name`, its log in a file read as it's written.
struct Agent {
    child: tokio::process::Child,
    log: PathBuf,
}

fn start(e: &Env, name: &str, vars: &[(&str, &str)]) -> Agent {
    // Truncated by a restart under the same name: only this run's lines.
    let log = e.root.join(format!("headless-{name}.log"));
    let mut c = e.command(&["--headless", "--name", name]);
    c.envs(vars.iter().copied())
        .stderr(std::fs::File::create(&log).unwrap());
    Agent {
        child: c.spawn().unwrap(),
        log,
    }
}

impl Agent {
    fn said(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    async fn wait_for(&self, text: &str) {
        let start = Instant::now();
        while !self.said().contains(text) {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "never said {text:?}:\n{}",
                self.said()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// SIGTERM, as a service manager stops it; its exit and its log.
    async fn stop(self) -> (Out, String) {
        let pid = self.child.id().unwrap() as i32;
        unsafe { kill(pid, 15) };
        let out = finish(self.child).await;
        let said = std::fs::read_to_string(&self.log).unwrap_or_default();
        (out, said)
    }
}

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

/// Script lines for a `telchar run` that, given `prompt`, sends `body` to
/// `to` on the local bus, waits for the answer, and says `done`.
fn sender(script: Script, label: &str, prompt: &str, to: &str, body: &str, done: &str) -> Script {
    script
        .then(
            &format!("{label}-send"),
            M::tools().and(M::prompt(prompt)).and(M::step(0)),
            Reply::call("bus_send", json!({"to": to, "body": body})),
        )
        .then(
            &format!("{label}-wait"),
            M::tools().and(M::prompt(prompt)).and(M::step(1)),
            Reply::call("bus_wait", json!({"timeout": 60})),
        )
        .always(
            label,
            M::tools().and(M::prompt(prompt)).and(M::step(2)),
            Reply::text(done),
        )
}

/// What the agent answered the run that `label` scripted (its `bus_wait`
/// result).
fn answer(m: &Model, label: &str) -> String {
    let asked = m.by(label);
    assert!(!asked.is_empty(), "no {label}: {:?}", m.unmatched());
    crate::model::results(asked.last().unwrap()).join("\n")
}

/// A `telchar run` asking with `prompt`.
async fn ask(e: &Env, prompt: &str) -> Out {
    e.run(&["run", "--format", "json", prompt]).await
}

#[tokio::test(flavor = "multi_thread")]
async fn headless_answers_local_requests_stops_on_sigterm_and_continues_after_a_restart() {
    let e = Env::new();
    let script = Script::new()
        .titled("Headless")
        .always(
            "first",
            M::prompt("What's the status?"),
            Reply::text("All green."),
        )
        .always("second", M::prompt("And now?"), Reply::text("Still green."));
    let script = sender(
        script,
        "ask1",
        "ask-one",
        "api",
        "What's the status?",
        "Asked.",
    );
    let script = sender(script, "ask2", "ask-two", "api", "And now?", "Asked again.");
    let script = sender(
        script,
        "ask3",
        "ask-three",
        "other",
        "What's the status?",
        "Asked other.",
    );
    let m = Model::start(script).await;
    e.config(&m.url, json!({}));

    let agent = start(&e, "api", &[]);
    agent.wait_for("started as api").await;
    ask(&e, "ask-one").await.ok();
    assert!(
        answer(&m, "ask1").contains("All green."),
        "{}",
        answer(&m, "ask1")
    );
    let (out, said) = agent.stop().await;
    assert_eq!(out.code, Some(0), "{}\n{said}", out.both());
    assert!(said.contains("local request"), "{said}");
    assert!(said.contains("stopped"), "{said}");
    assert!(
        out.stdout.is_empty(),
        "prints nothing on stdout: {}",
        out.stdout
    );
    let first = said
        .split("(session ")
        .nth(1)
        .and_then(|r| r.split(',').next())
        .unwrap()
        .to_string();

    // A restart continues the same session: its history carries over.
    let agent = start(&e, "api", &[]);
    agent
        .wait_for(&format!("continuing as api in {}", e.project.display()))
        .await;
    assert!(
        agent.said().contains(&format!("(session {first},")),
        "{}",
        agent.said()
    );
    ask(&e, "ask-two").await.ok();
    assert!(
        answer(&m, "ask2").contains("Still green."),
        "{}",
        answer(&m, "ask2")
    );
    let (out, said) = agent.stop().await;
    assert_eq!(out.code, Some(0), "{}\n{said}", out.both());
    let users = crate::harness::user_texts(&e.history(&first));
    assert!(
        users.iter().any(|u| u.contains("What's the status?")),
        "{users:?}"
    );
    assert!(users.iter().any(|u| u.contains("And now?")), "{users:?}");

    // Another name is another session.
    let agent = start(&e, "other", &[]);
    agent.wait_for("started as other").await;
    ask(&e, "ask-three").await.ok();
    assert!(
        answer(&m, "ask3").contains("All green."),
        "{}",
        answer(&m, "ask3")
    );
    let (_, said) = agent.stop().await;
    assert!(!said.contains(&first), "{said}");
}

/// Regression (D101): with `TAILBUS_AGENT` set, as tailbus's launcher
/// set it, `--headless` still never starts or contacts tailbus. It stays
/// on the local bus under `--name`.
#[tokio::test(flavor = "multi_thread")]
async fn headless_never_joins_tailbus_even_with_tailbus_agent_set() {
    let Some(py) = python() else { return };
    let e = Env::new();
    let script = Script::new().titled("Headless").always(
        "local",
        M::prompt("Local question"),
        Reply::text("Local answer."),
    );
    let script = sender(script, "ask", "ask-it", "api", "Local question", "Asked.");
    let m = Model::start(script).await;
    e.config(&m.url, json!({}));
    let b = fake_tailbus(&e, py);
    // A request waiting on tailbus that it must never take.
    std::fs::write(
        &b.inbox,
        json!([{"id": "01A", "kind": "request", "from": "helper@m", "to": "tb@m",
                "body": "Tailbus question", "expects_reply": true, "created_at": 1, "owner": null}])
        .to_string(),
    )
    .unwrap();
    let bin = b.bin.display().to_string();
    let agent = start(&e, "api", &[("TAILBUS_AGENT", "tb"), ("TAILBUS_BIN", &bin)]);
    agent.wait_for("started as api").await;
    ask(&e, "ask-it").await.ok();
    assert!(
        answer(&m, "ask").contains("Local answer."),
        "{}",
        answer(&m, "ask")
    );
    let (out, said) = agent.stop().await;
    assert_eq!(out.code, Some(0), "{}\n{said}", out.both());
    assert!(
        !b.log.exists(),
        "tailbus was started: {}",
        std::fs::read_to_string(&b.log).unwrap_or_default()
    );
    assert!(!said.contains("tailbus"), "{said}");
    assert!(m
        .seen()
        .iter()
        .all(|s| !crate::model::prompt(&s.body).contains("Tailbus question")));
}

#[tokio::test(flavor = "multi_thread")]
async fn headless_needs_a_name_the_local_bus_takes() {
    let e = Env::new();
    let m = Model::start(Script::new()).await;
    e.config(&m.url, json!({}));
    // No `--name`: a usage error, whatever `TAILBUS_AGENT` says.
    let out = e.run(&["--headless"]).await;
    assert_eq!(out.code, Some(2), "{}", out.both());
    assert!(out.stderr.contains("--name"), "{}", out.both());
    let mut c = e.command(&["--headless"]);
    c.env("TAILBUS_AGENT", "api");
    let out = finish(c.spawn().unwrap()).await;
    assert_eq!(out.code, Some(2), "{}", out.both());
    // A name the bus wouldn't take.
    for bad in ["Not A Name", "-x", "a--b", "1abc", "api-", ""] {
        let flag = format!("--name={bad}");
        let out = e.run(&["--headless", &flag]).await;
        assert_eq!(out.code, Some(2), "{bad:?}: {}", out.both());
        assert!(
            out.stderr.contains("not a local bus name"),
            "{bad:?}: {}",
            out.both()
        );
    }
    // `--name` is only for `--headless`.
    let out = e.run(&["--name", "api"]).await;
    assert_eq!(out.code, Some(2), "{}", out.both());
    // And it's no interactive flag's partner.
    let out = e.run(&["--headless", "--name", "api", "--auto"]).await;
    assert_eq!(out.code, Some(2), "{}", out.both());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_permission_that_would_ask_is_refused_headless() {
    let e = Env::new();
    let outside = e.root.join("outside.txt");
    std::fs::write(&outside, "secret").unwrap();
    let script = Script::new()
        .titled("Headless")
        .then(
            "read",
            M::prompt("Read it").and(M::step(0)),
            Reply::call("read", json!({"path": outside.display().to_string()})),
        )
        .always(
            "after",
            M::prompt("Read it").and(M::step(1)),
            Reply::text("Couldn't read it."),
        );
    let script = sender(script, "ask", "ask-it", "api", "Read it", "Asked.");
    let m = Model::start(script).await;
    e.config(&m.url, json!({}));
    let agent = start(&e, "api", &[]);
    agent.wait_for("started as api").await;
    ask(&e, "ask-it").await.ok();
    assert!(
        answer(&m, "ask").contains("Couldn't read it."),
        "{}",
        answer(&m, "ask")
    );
    agent.stop().await;
    let results: Vec<String> = m
        .by("after")
        .iter()
        .flat_map(crate::model::results)
        .collect();
    assert!(
        results.iter().any(|r| r.contains("headless agent")),
        "{results:?}"
    );
    assert!(!results.iter().any(|r| r.contains("secret")), "{results:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sigterm_while_serving_tells_the_sender_it_was_shut_down() {
    let e = Env::new();
    let script = Script::new().titled("Headless").always(
        "slow",
        M::prompt("Take your time"),
        Reply::text("Thinking").then_stall(),
    );
    let script = sender(script, "ask", "ask-it", "api", "Take your time", "Asked.");
    let m = Model::start(script).await;
    e.config(&m.url, json!({}));
    let agent = start(&e, "api", &[]);
    agent.wait_for("started as api").await;
    let run = {
        let child = e
            .command(&["run", "--format", "json", "ask-it"])
            .spawn()
            .unwrap();
        tokio::spawn(finish(child))
    };
    agent.wait_for("local request").await;
    let start_wait = Instant::now();
    while m.by("slow").is_empty() {
        assert!(
            start_wait.elapsed() < Duration::from_secs(30),
            "never asked"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (out, said) = agent.stop().await;
    assert_eq!(out.code, Some(0), "{}\n{said}", out.both());
    run.await.unwrap().ok();
    assert!(
        answer(&m, "ask").contains("shut down"),
        "{}",
        answer(&m, "ask")
    );
}

/// D101: a name a running session holds isn't taken from it, and the
/// agent doesn't run under another: it exits 1, its log naming the holder.
/// The holder keeps answering.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_a_running_session_holds_stops_the_agent() {
    let e = Env::new();
    let script = Script::new().titled("Headless").always(
        "q",
        M::prompt("Still there?"),
        Reply::text("Yes."),
    );
    let script = sender(script, "ask", "ask-it", "api", "Still there?", "Asked.");
    let m = Model::start(script).await;
    e.config(&m.url, json!({}));
    let session_of = |a: &Agent| {
        a.said()
            .split("(session ")
            .nth(1)
            .and_then(|r| r.split(',').next())
            .unwrap()
            .to_string()
    };
    let first = start(&e, "api", &[]);
    first.wait_for("started as api").await;
    let held_by = session_of(&first);
    // Continuing the holder's own session (the newest under the name).
    {
        let args = ["--headless", "--name", "api"];
        let mut c = e.command(&args);
        let out = tokio::time::timeout(Duration::from_secs(60), finish(c.spawn().unwrap()))
            .await
            .expect("the second agent kept running");
        assert_eq!(out.code, Some(1), "{args:?}: {}", out.both());
        assert!(
            out.stderr.contains(&format!(
                "the name api on the local bus is taken by a running headless agent (session {held_by}"
            )),
            "{args:?}: {}",
            out.both()
        );
        assert!(out.stderr.contains("another --name"), "{}", out.both());
        assert!(!out.stderr.contains("started as"), "{}", out.both());
    }
    ask(&e, "ask-it").await.ok();
    assert!(answer(&m, "ask").contains("Yes."), "{}", answer(&m, "ask"));
    let (out, said) = first.stop().await;
    assert_eq!(out.code, Some(0), "{}\n{said}", out.both());

    // An interactive session named on the bus holds it the same way.
    let Some(mut ui) = crate::tui::Ui::start(&e, "") else {
        return;
    };
    ui.wait_for("/help for commands").await;
    ui.send(b"/bus name web\r").await;
    ui.wait_for("now web on the bus").await;
    let mut c = e.command(&["--headless", "--name", "web"]);
    let out = tokio::time::timeout(Duration::from_secs(60), finish(c.spawn().unwrap()))
        .await
        .expect("the agent kept running");
    assert_eq!(out.code, Some(1), "{}", out.both());
    assert!(
        out.stderr
            .contains("the name web on the local bus is taken by a running session (session "),
        "{}",
        out.both()
    );
}

/// D101: the bus switches don't apply to a headless agent, whose only way
/// in is the local bus: with `"bus": false` or `TELCHAR_BUS=0` it's still
/// on it, and answers.
#[tokio::test(flavor = "multi_thread")]
async fn headless_is_on_the_bus_whatever_the_bus_switches_say() {
    let e = Env::new();
    let script = Script::new().titled("Headless").always(
        "q",
        M::prompt("Are you on?"),
        Reply::text("On the bus."),
    );
    let script = sender(
        script,
        "a1",
        "ask-off-config",
        "cfg",
        "Are you on?",
        "Asked.",
    );
    let script = sender(script, "a2", "ask-off-env", "env", "Are you on?", "Asked.");
    let m = Model::start(script).await;
    e.config(&m.url, json!({}));
    for (label, prompt, name, vars) in [
        (
            "a1",
            "ask-off-config",
            "cfg",
            [("TELCHAR_CONFIG_CONTENT", r#"{"bus": false}"#)],
        ),
        ("a2", "ask-off-env", "env", [("TELCHAR_BUS", "0")]),
    ] {
        let agent = start(&e, name, &vars);
        agent.wait_for(&format!("started as {name}")).await;
        ask(&e, prompt).await.ok();
        assert!(
            answer(&m, label).contains("On the bus."),
            "{name}: {}\n{}",
            answer(&m, label),
            agent.said()
        );
        let (out, said) = agent.stop().await;
        assert_eq!(out.code, Some(0), "{}\n{said}", out.both());
    }
}

/// D101: `--headless` takes `TAILBUS_AGENT` out of its environment, so a
/// shell command it runs (and any MCP server or child) doesn't see it.
#[tokio::test(flavor = "multi_thread")]
async fn a_headless_agents_commands_dont_see_tailbus_agent() {
    let e = Env::new();
    let script = Script::new()
        .titled("Headless")
        .then(
            "shell",
            M::prompt("Check the env").and(M::step(0)),
            Reply::call(
                "shell",
                json!({"command": "echo \"TB=${TAILBUS_AGENT:-unset}\"", "description": "env"}),
            ),
        )
        .always(
            "after",
            M::prompt("Check the env").and(M::step(1)),
            Reply::text("Checked."),
        );
    let script = sender(script, "ask", "ask-it", "api", "Check the env", "Asked.");
    let m = Model::start(script).await;
    e.config(
        &m.url,
        json!({"permissions": [{"action": "shell", "resource": "*", "effect": "allow"}]}),
    );
    let agent = start(&e, "api", &[("TAILBUS_AGENT", "tb")]);
    agent.wait_for("started as api").await;
    ask(&e, "ask-it").await.ok();
    assert!(
        answer(&m, "ask").contains("Checked."),
        "{}",
        answer(&m, "ask")
    );
    agent.stop().await;
    let results: Vec<String> = m
        .by("after")
        .iter()
        .flat_map(crate::model::results)
        .collect();
    assert!(
        results.iter().any(|r| r.contains("TB=unset")),
        "{results:?}"
    );
    assert!(!results.iter().any(|r| r.contains("TB=tb")), "{results:?}");
}
