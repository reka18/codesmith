//! A headless agent's asks reach the session whose request it serves
//! (D101): `telchar --headless --name api` against a scripted model, and
//! foreground members of the world's local bus sending it requests and
//! answering its asks as the UI would. Permissions answered once, for the
//! session and declined; a question answered and dismissed; the sender
//! leaving mid-ask; no answer in time; two senders at once, each asked
//! only about its own request. The UI showing an ask is at the end.

use crate::harness::Env;
use crate::headless::{member, response, send, start};
use crate::model::{Model, Reply, Script, M};
use serde_json::json;
use std::time::{Duration, Instant};
use telchar::core::bus::ask::{AnswerBody, AskBody};
use telchar::core::bus::{self, Kind, Message, SessionKind};
use telchar::core::permission::Reply as Answer;

const T: Duration = Duration::from_secs(60);

/// The next ask (or withdrawal) `rx` gets.
async fn next(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Message>, kind: Kind) -> Message {
    let start = Instant::now();
    loop {
        let left = T.saturating_sub(start.elapsed());
        let m = tokio::time::timeout(left, rx.recv())
            .await
            .unwrap_or_else(|_| panic!("no {kind:?}"))
            .expect("open");
        if m.kind == kind {
            return m;
        }
    }
}

async fn reply(b: &bus::Bus, ask: &Message, a: &AnswerBody) {
    b.send(
        "",
        Kind::Answer,
        &serde_json::to_string(a).unwrap(),
        Some(&ask.id),
        0,
    )
    .await
    .unwrap();
    let _ = b.ack(&ask.id).await;
}

/// Script lines: given `prompt`, the agent reads `path` (outside its
/// project, so it asks) `reads` times, then says what the last read
/// returned.
fn reads(script: Script, label: &str, prompt: &str, path: &str, reads: usize) -> Script {
    let mut s = script;
    for i in 0..reads {
        s = s.always(
            &format!("{label}-{i}"),
            M::tools().and(M::prompt(prompt)).and(M::step(i)),
            Reply::call("read", json!({"path": path})),
        );
    }
    s.always(
        label,
        M::tools().and(M::prompt(prompt)).and(M::step(reads)),
        Reply::text("Done."),
    )
}

/// What the agent's model got back from its tools before saying `label`.
fn results(m: &Model, label: &str) -> String {
    m.by(label)
        .last()
        .map(|b| crate::model::results(b).join("\n"))
        .unwrap_or_default()
}

/// A file in a folder of its own outside the project (an approval for
/// the session covers its folder).
fn outside(e: &Env, name: &str, text: &str) -> String {
    let dir = e.root.join(format!("outside-{}", name.replace('.', "-")));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p.display().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_permission_asks_are_answered_by_the_sender() {
    let e = Env::new();
    let a = outside(&e, "a.txt", "alpha-secret");
    let b = outside(&e, "b.txt", "beta-secret");
    let script = Script::new().titled("Headless");
    let script = reads(script, "once", "Read alpha once", &a, 1);
    let script = reads(script, "session", "Read alpha twice", &a, 2);
    let script = reads(script, "declined", "Read b", &b, 1);
    let m = Model::start(script).await;
    e.config(&m.url, json!({}));
    let agent = start(&e, "api", &[]);
    agent.wait_for("started as api").await;
    let ui = member(&e, "ses_ui", Some(SessionKind::Interactive)).await;
    let mut rx = ui.incoming().unwrap();

    // Once: asked, said who's asking and about what, and approved.
    let id = send(&ui, "api", "Read alpha once").await;
    let ask = next(&mut rx, Kind::Ask).await;
    assert_eq!(ask.reply_to.as_deref(), Some(id.as_str()));
    assert_eq!(ask.from_name, "api");
    assert_eq!(ask.from_kind, Some(SessionKind::Headless));
    let body: AskBody = serde_json::from_str(&ask.body).unwrap();
    let AskBody::Permission { resources, .. } = &body else {
        panic!("{body:?}")
    };
    assert!(resources.iter().any(|r| r.contains("outside")), "{body:?}");
    reply(&ui, &ask, &AnswerBody::of_reply(&Answer::Once)).await;
    assert_eq!(response(&ui, &id).await, "Done.");
    assert!(
        results(&m, "once").contains("alpha-secret"),
        "{}",
        results(&m, "once")
    );

    // For the session (or "always", which counts as that): asked once for
    // two reads.
    let id = send(&ui, "api", "Read alpha twice").await;
    let ask = next(&mut rx, Kind::Ask).await;
    reply(&ui, &ask, &AnswerBody::of_reply(&Answer::Always)).await;
    assert_eq!(response(&ui, &id).await, "Done.");
    assert!(results(&m, "session").contains("alpha-secret"));
    assert!(
        ui.inbox(None)
            .await
            .unwrap()
            .iter()
            .all(|p| p.kind != Kind::Ask),
        "asked again"
    );

    // Declined, with what the user said: the model hears it, and reads
    // nothing.
    let id = send(&ui, "api", "Read b").await;
    let ask = next(&mut rx, Kind::Ask).await;
    reply(
        &ui,
        &ask,
        &AnswerBody::of_reply(&Answer::Reject(Some("not that one".into()))),
    )
    .await;
    response(&ui, &id).await;
    let r = results(&m, "declined");
    assert!(r.contains("declined this: not that one"), "{r}");
    assert!(!r.contains("beta-secret"), "{r}");
    // A cancel refuses too, saying so.
    let id = send(&ui, "api", "Read b").await;
    let ask = next(&mut rx, Kind::Ask).await;
    reply(&ui, &ask, &AnswerBody::cancelled("the prompt was closed")).await;
    response(&ui, &id).await;
    let r = results(&m, "declined");
    assert!(
        r.contains("cancelled") && r.contains("the prompt was closed"),
        "{r}"
    );
    assert!(!r.contains("beta-secret"), "{r}");
    let (out, said) = agent.stop().await;
    assert_eq!(out.code, Some(0), "{}\n{said}", out.both());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_question_is_answered_or_dismissed_by_the_sender() {
    let e = Env::new();
    let question = json!({"questions": [{"question": "Which colour?", "header": "Colour",
        "options": [{"label": "Red", "description": "warm"}, {"label": "Blue", "description": "cool"}]}]});
    let script = Script::new()
        .titled("Headless")
        .always(
            "ask",
            M::tools().and(M::prompt("Pick one")).and(M::step(0)),
            Reply::call("question", question),
        )
        .always(
            "after",
            M::tools().and(M::prompt("Pick one")).and(M::step(1)),
            Reply::text("Picked."),
        );
    let m = Model::start(script).await;
    e.config(&m.url, json!({}));
    let agent = start(&e, "api", &[]);
    agent.wait_for("started as api").await;
    let ui = member(&e, "ses_bg", Some(SessionKind::Background)).await;
    let mut rx = ui.incoming().unwrap();

    let id = send(&ui, "api", "Pick one").await;
    let ask = next(&mut rx, Kind::Ask).await;
    let AskBody::Question { prompts } = serde_json::from_str(&ask.body).unwrap() else {
        panic!("{}", ask.body)
    };
    assert_eq!(prompts[0].question, "Which colour?");
    reply(
        &ui,
        &ask,
        &AnswerBody {
            answers: Some(vec![vec!["Blue".into()]]),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(response(&ui, &id).await, "Picked.");
    assert!(
        results(&m, "after").contains("Blue"),
        "{}",
        results(&m, "after")
    );

    // Dismissed: as when the user dismisses a question, the turn stops.
    let before = m.by("after").len();
    let id = send(&ui, "api", "Pick one").await;
    let ask = next(&mut rx, Kind::Ask).await;
    reply(
        &ui,
        &ask,
        &AnswerBody::cancelled("the questions were dismissed"),
    )
    .await;
    response(&ui, &id).await;
    assert_eq!(m.by("after").len(), before, "the turn went on");
    agent.stop().await;
}

/// The sender leaving the bus while asked, and nobody answering in time
/// (`remote.prompt_timeout`): each refuses with the reason, and the ask
/// is withdrawn.
#[tokio::test(flavor = "multi_thread")]
async fn an_ask_with_nobody_to_answer_is_refused() {
    let e = Env::new();
    let a = outside(&e, "a.txt", "alpha-secret");
    let script = Script::new().titled("Headless");
    let script = reads(script, "gone", "Read when gone", &a, 1);
    let script = reads(script, "late", "Read too late", &a, 1);
    let m = Model::start(script).await;
    e.config(&m.url, json!({"remote": {"prompt_timeout": "3s"}}));
    let agent = start(&e, "api", &[]);
    agent.wait_for("started as api").await;

    // The sender leaves mid-ask.
    {
        let ui = member(&e, "ses_gone", Some(SessionKind::Interactive)).await;
        let mut rx = ui.incoming().unwrap();
        send(&ui, "api", "Read when gone").await;
        next(&mut rx, Kind::Ask).await;
    }
    let start_wait = Instant::now();
    while m.by("gone").is_empty() {
        assert!(start_wait.elapsed() < T, "never refused");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let r = results(&m, "gone");
    assert!(r.contains("left the bus"), "{r}");
    assert!(!r.contains("alpha-secret"), "{r}");

    // Nobody answers in time.
    let ui = member(&e, "ses_late", Some(SessionKind::Interactive)).await;
    let mut rx = ui.incoming().unwrap();
    let id = send(&ui, "api", "Read too late").await;
    let ask = next(&mut rx, Kind::Ask).await;
    let gone = next(&mut rx, Kind::Answer).await;
    assert_eq!(gone.reply_to.as_deref(), Some(ask.id.as_str()));
    let w: AnswerBody = serde_json::from_str(&gone.body).unwrap();
    assert!(w
        .withdrawn
        .unwrap()
        .contains("nobody answered within 3 seconds"));
    response(&ui, &id).await;
    let r = results(&m, "late");
    assert!(r.contains("answered within 3 seconds"), "{r}");
    // Answering now changes nothing: the bus refuses it.
    let e2 = ui
        .send(
            "",
            Kind::Answer,
            &serde_json::to_string(&AnswerBody::of_reply(&Answer::Once)).unwrap(),
            Some(&ask.id),
            0,
        )
        .await
        .unwrap_err();
    assert!(e2.contains("already answered"), "{e2}");
    let (out, said) = agent.stop().await;
    assert_eq!(out.code, Some(0), "{}\n{said}", out.both());
}

/// SIGTERM while an ask waits (with no timeout): the agent withdraws it
/// and stops at once, telling the sender it was shut down.
#[tokio::test(flavor = "multi_thread")]
async fn sigterm_while_an_ask_waits_stops_at_once() {
    let e = Env::new();
    let a = outside(&e, "a.txt", "alpha-secret");
    let script = reads(Script::new().titled("Headless"), "r", "Read it", &a, 1);
    let m = Model::start(script).await;
    e.config(&m.url, json!({"remote": {"prompt_timeout": 0}}));
    let agent = start(&e, "api", &[]);
    agent.wait_for("started as api").await;
    let ui = member(&e, "ses_ui", Some(SessionKind::Interactive)).await;
    let mut rx = ui.incoming().unwrap();
    let id = send(&ui, "api", "Read it").await;
    let ask = next(&mut rx, Kind::Ask).await;
    let t0 = Instant::now();
    let (out, said) = agent.stop().await;
    assert_eq!(out.code, Some(0), "{}\n{said}", out.both());
    assert!(
        t0.elapsed() < Duration::from_secs(20),
        "took {:?}",
        t0.elapsed()
    );
    let w = next(&mut rx, Kind::Answer).await;
    assert_eq!(w.reply_to.as_deref(), Some(ask.id.as_str()));
    assert!(w.body.contains("shutting down"), "{}", w.body);
    assert!(response(&ui, &id).await.contains("shut down"));
    let _ = m;
}

/// Two senders' requests at once: the agent serves them in turn, and
/// each one's ask goes to its own sender only.
#[tokio::test(flavor = "multi_thread")]
async fn two_senders_each_get_their_own_asks() {
    let e = Env::new();
    let a = outside(&e, "a.txt", "alpha-secret");
    let b = outside(&e, "b.txt", "beta-secret");
    let script = Script::new().titled("Headless");
    let script = reads(script, "ra", "Read a for one", &a, 1);
    let script = reads(script, "rb", "Read b for two", &b, 1);
    let m = Model::start(script).await;
    e.config(&m.url, json!({}));
    let agent = start(&e, "api", &[]);
    agent.wait_for("started as api").await;
    let one = member(&e, "ses_one", Some(SessionKind::Interactive)).await;
    let two = member(&e, "ses_two", Some(SessionKind::Background)).await;
    let (rx1, rx2) = (one.incoming().unwrap(), two.incoming().unwrap());
    let (id1, id2) = tokio::join!(
        send(&one, "api", "Read a for one"),
        send(&two, "api", "Read b for two")
    );
    let answer = |b: bus::Bus,
                  mut rx: tokio::sync::mpsc::UnboundedReceiver<Message>,
                  want: String,
                  id: String| async move {
        let ask = next(&mut rx, Kind::Ask).await;
        assert_eq!(ask.reply_to.as_deref(), Some(id.as_str()));
        assert!(ask.body.contains(&want), "{}", ask.body);
        reply(&b, &ask, &AnswerBody::of_reply(&Answer::Once)).await;
        let r = response(&b, &id).await;
        (r, rx)
    };
    let ((r1, mut rx1), (r2, mut rx2)) = tokio::join!(
        answer(one.clone(), rx1, "a.txt".into(), id1),
        answer(two.clone(), rx2, "b.txt".into(), id2)
    );
    assert_eq!((r1.as_str(), r2.as_str()), ("Done.", "Done."));
    assert!(results(&m, "ra").contains("alpha-secret"));
    assert!(results(&m, "rb").contains("beta-secret"));
    // Nothing else came to either.
    tokio::time::sleep(Duration::from_millis(300)).await;
    for rx in [&mut rx1, &mut rx2] {
        while let Ok(x) = rx.try_recv() {
            assert!(x.kind != Kind::Ask, "an extra ask: {x:?}");
        }
    }
    agent.stop().await;
}

/// The UI shows an agent's ask as its usual permission prompt, saying
/// who is asking, while its own turn waits for the answer; approving it
/// lets the agent go on.
#[tokio::test(flavor = "multi_thread")]
async fn the_ui_shows_an_agents_ask_as_its_permission_prompt() {
    let e = Env::new();
    let a = outside(&e, "a.txt", "alpha-secret");
    let script = Script::new().titled("Session");
    let script = reads(script, "agent", "Read a please", &a, 1);
    let script = script
        .always(
            "ui-send",
            M::tools().and(M::prompt("ask-api")).and(M::step(0)),
            Reply::call("bus_send", json!({"to": "api", "body": "Read a please"})),
        )
        .always(
            "ui-wait",
            M::tools().and(M::prompt("ask-api")).and(M::step(1)),
            Reply::call("bus_wait", json!({"timeout": 120})),
        )
        .always(
            "ui-done",
            M::tools().and(M::prompt("ask-api")).and(M::step(2)),
            Reply::text("The agent answered."),
        );
    let m = Model::start(script).await;
    e.config(&m.url, json!({}));
    let agent = start(&e, "api", &[]);
    agent.wait_for("started as api").await;
    let Some(mut ui) = crate::tui::Ui::start(&e, "") else {
        agent.stop().await;
        return;
    };
    ui.wait_for("/help for commands").await;
    ui.send(b"ask-api\r").await;
    ui.wait_for("requested by api (headless agent)").await;
    ui.wait_for("asked by api, working on your request").await;
    // Allow once.
    ui.send(b"y").await;
    ui.wait_for("The agent answered.").await;
    assert!(
        results(&m, "agent").contains("alpha-secret"),
        "{}",
        results(&m, "agent")
    );
    agent.stop().await;
}
