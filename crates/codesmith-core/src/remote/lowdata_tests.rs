//! Low data mode end to end, in process (D63): `?detail=low` on the event
//! streams, the snapshot and `/messages`, a tool's output on demand, and
//! `?limit=` on the snapshot, through the real gateway, an owner's hub and
//! fake device keys. See [`super::watch_tests`] for the harness.

use super::client::{Transcript, Verdict};
use super::low::tests::shown;
use super::low::{cut, CUT_SIDE};
use super::phone::Events;
use super::store::Scope;
use super::tap::{Limits, Origin, Tap, JOB_PAGE};
use super::watch_tests::{get, instant, next, stream, subscribe, W, WAIT};
use codesmith_ai::{Message, Part, Reasoning, Role};
use serde_json::{json, Value};

fn lines(n: usize) -> String {
    (0..n).map(|i| format!("line {i}\n")).collect()
}

fn result(id: &str, content: &str, is_error: bool) -> Message {
    Message {
        role: Role::User,
        parts: vec![Part::ToolResult {
            id: id.into(),
            name: "shell".into(),
            content: content.into(),
            is_error,
            media: vec![],
        }],
    }
}

fn assistant(parts: Vec<Part>) -> Message {
    Message {
        role: Role::Assistant,
        parts,
    }
}

/// A stored subagent's session under `parent`.
fn child(w: &W, id: &str, parent: &str) {
    let now = crate::store::now();
    w.sessions()
        .create(&crate::store::Info {
            id: id.into(),
            directory: "/p".into(),
            title: None,
            agent: "general".into(),
            model: "m/x".into(),
            parent_id: Some(parent.into()),
            created: now,
            updated: now,
            usage: Default::default(),
        })
        .unwrap();
}

/// The events of `e` up to and including the first of type `last`.
async fn until(e: &mut Events, last: &str) -> Vec<(Option<String>, Value)> {
    let mut out = vec![];
    loop {
        let (id, v) = next(e).await;
        let end = v["type"] == last;
        out.push((id, v));
        if end {
            return out;
        }
    }
}

/// A turn with everything low detail trims and everything it mustn't.
fn turn(t: &Tap) {
    let big = lines(300);
    t.turn_start(&Origin::terminal(), Some("look around"));
    for d in ["Let me ", "think ", "about it."] {
        t.push(json!({"type": "reasoning", "delta": d}));
    }
    t.push(json!({"type": "text", "delta": "Look"}));
    t.push(json!({"type": "text", "delta": "ing."}));
    t.push(
        json!({"type": "tool_start", "id": "c1", "name": "shell", "input": {"command": "ls -R"}}),
    );
    for i in 0..50 {
        t.push(json!({"type": "tool_output", "id": "c1", "delta": format!("line {i}\n")}));
        if i % 10 == 0 {
            t.push(json!({"type": "tool_progress", "id": "c1", "metadata": {"lines": i}}));
        }
    }
    t.push(
        json!({"type": "permission", "id": "p1", "action": "edit", "resources": ["db.rs"],
                  "title": "Edit db.rs", "save": [], "diff": big}),
    );
    t.push(
        json!({"type": "prompt_resolved", "id": "p1", "kind": "permission", "reply": "once",
                  "by": {"kind": "terminal", "name": ""}}),
    );
    t.push(json!({"type": "tool_end", "id": "c1", "name": "shell", "output": big, "error": false}));
    t.push(json!({"type": "child_start", "session": "ses_sub", "title": "explore"}));
    t.push(json!({"type": "child_reasoning", "session": "ses_sub", "delta": "hm"}));
    t.push(json!({"type": "child_reasoning", "session": "ses_sub", "delta": "mm"}));
    t.push(json!({"type": "child_text", "session": "ses_sub", "delta": "Found"}));
    t.push(json!({"type": "child_text", "session": "ses_sub", "delta": " it."}));
    t.push(json!({"type": "child_end", "session": "ses_sub", "status": "done"}));
    t.push(json!({"type": "reasoning", "delta": "So"}));
    t.push(json!({"type": "tool_start", "id": "c2", "name": "write",
                  "input": {"path": "notes.md", "content": big}}));
    t.push(json!({"type": "tool_end", "id": "c2", "name": "write", "output": "wrote notes.md", "error": false}));
    t.push(json!({"type": "text", "delta": "Done."}));
    t.mirror().unwrap().done(None, json!({}), 0, None);
}

/// L2–L10 end to end. A phone following in low detail gets the trimmed
/// turn with the full stream's own seqs, a phone following in full gets
/// what it always did, and a low phone that stops at any event and
/// resumes shows what the one that stayed shows.
#[tokio::test(flavor = "multi_thread")]
async fn a_low_stream_is_the_full_one_trimmed_and_resumes_the_same() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    let tap = w.tap("ses_a").await;
    let (_p, c) = w.phone(&[("ses_a", Scope::Watch)]).await;
    let snap = get(&c, "/v1/sessions/ses_a").await.body;
    let start = format!("{}:{}", snap["epoch"].as_str().unwrap(), snap["events_seq"]);
    let mut full = subscribe(&c, "ses_a").await;
    let mut low = stream(&c, "/v1/sessions/ses_a/events?detail=low", Some(&start)).await;
    assert_eq!(low.status, 200);
    turn(&tap);
    let full = until(&mut full, "done").await;
    let low = until(&mut low, "done").await;
    let big = lines(300);
    let kinds: Vec<&str> = low
        .iter()
        .map(|(_, v)| v["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "turn_start",
            "user_message",
            "reasoning_start",
            "text",
            "tool_start",
            "permission",
            "prompt_resolved",
            "tool_end",
            "child_start",
            "child_reasoning_start",
            "child_text",
            "child_end",
            "reasoning_start",
            "tool_start",
            "tool_end",
            "text",
            "done"
        ]
    );
    assert_eq!((full.len(), low.len()), (77, 17));
    // Nothing is renumbered: each low event has the id, seq and ts of a
    // full one, in order, and the app's cursor takes every one of them.
    let mut t = Transcript::default();
    let mut prev = 0;
    for (id, v) in &low {
        let seq = v["seq"].as_u64().unwrap();
        assert_eq!(
            id.as_deref(),
            Some(format!("{}:{seq}", w.hub.epoch()).as_str())
        );
        let (fid, f) = full.iter().find(|(_, f)| f["seq"] == v["seq"]).unwrap();
        assert_eq!((fid, &f["ts"], &f["turn"]), (id, &v["ts"], &v["turn"]));
        assert!(seq > prev);
        prev = seq;
        assert!(
            matches!(t.deliver(id.as_deref(), v), Verdict::Apply(Some(_))),
            "{v}"
        );
    }
    assert_eq!(t.resets, 0);
    let by = |kind: &str, n: usize| -> &Value {
        &low.iter()
            .filter(|(_, v)| v["type"] == kind)
            .nth(n)
            .unwrap()
            .1
    };
    // Thinking: a marker with no text, where the block began.
    let marker = by("reasoning_start", 0);
    assert!(marker.get("delta").is_none() && marker.get("child").is_none());
    assert_eq!(
        marker["seq"],
        full.iter()
            .find(|(_, f)| f["type"] == "reasoning")
            .unwrap()
            .1["seq"]
    );
    assert_eq!(by("child_reasoning_start", 0)["child"], "ses_sub");
    assert!(
        !low.iter().any(|(_, v)| v.to_string().contains("think")),
        "no reasoning text"
    );
    // Text: one event a block, from its first seq to its last.
    let text = by("text", 0);
    assert_eq!(text["delta"], "Looking.");
    assert_eq!(
        text["merged_from"].as_u64().unwrap() + 1,
        text["seq"].as_u64().unwrap()
    );
    assert_eq!(by("child_text", 0)["delta"], "Found it.");
    assert_eq!(by("text", 1)["delta"], "Done.");
    assert!(by("text", 1).get("merged_from").is_none());
    // A long result: cut, and saying so. A short one: as it is.
    let end = by("tool_end", 0);
    assert_eq!(end["output"], cut(&big).unwrap());
    assert_eq!(
        (end["truncated"].clone(), end["full_bytes"].clone()),
        (json!(true), json!(big.len()))
    );
    assert_eq!(by("tool_end", 1)["output"], "wrote notes.md");
    assert!(by("tool_end", 1).get("truncated").is_none());
    // What a person decides on, and a call's input: whole (L18, L9).
    assert_eq!(by("permission", 0)["diff"], big);
    assert_eq!(by("tool_start", 1)["input"]["content"], big);
    let bytes = |evs: &[(Option<String>, Value)]| -> usize {
        evs.iter().map(|(_, v)| v.to_string().len()).sum()
    };
    assert!(
        bytes(&low) * 2 < bytes(&full),
        "{} of {}",
        bytes(&low),
        bytes(&full)
    );
    // The full stream is what it always was.
    assert_eq!(
        full.iter()
            .filter(|(_, v)| v["type"] == "tool_output")
            .count(),
        50
    );
    assert_eq!(
        full.iter()
            .filter(|(_, v)| v["type"] == "reasoning")
            .count(),
        4
    );
    assert_eq!(
        full.iter()
            .find(|(_, v)| v["type"] == "tool_end")
            .unwrap()
            .1["output"],
        big
    );
    assert!(!full
        .iter()
        .any(|(_, v)| v["type"].as_str().unwrap().ends_with("reasoning_start")));
    // Stop at each event it was sent, and before any: the same in the end.
    let live: Vec<Value> = low.iter().map(|(_, v)| v.clone()).collect();
    let want = shown(&live);
    let cursors =
        std::iter::once(start.clone()).chain(low.iter().map(|(id, _)| id.clone().unwrap()));
    for cursor in cursors {
        let at: u64 = cursor.rsplit_once(':').unwrap().1.parse().unwrap();
        let mut got: Vec<Value> = live
            .iter()
            .filter(|v| v["seq"].as_u64().unwrap() <= at)
            .cloned()
            .collect();
        if at < prev {
            let mut e = stream(&c, "/v1/sessions/ses_a/events?detail=low", Some(&cursor)).await;
            let mut t = Transcript::default();
            t.cursor = super::client::Cursor::parse(&cursor);
            for (id, v) in until(&mut e, "done").await {
                assert!(
                    matches!(t.deliver(id.as_deref(), &v), Verdict::Apply(Some(_))),
                    "{cursor}: {v}"
                );
                got.push(v);
            }
        }
        assert_eq!(shown(&got), want, "resumed from {cursor}");
    }
    // A low cursor is good in a full stream, and a full one in a low.
    let marker_id = low[2].0.clone().unwrap();
    let mut e = stream(&c, "/v1/sessions/ses_a/events", Some(&marker_id)).await;
    let rest = until(&mut e, "done").await;
    assert_eq!(
        rest[0].1["type"], "reasoning",
        "everything after it, in full"
    );
    assert_eq!(
        rest[0].1["merged_from"].as_u64().unwrap(),
        low[2].1["seq"].as_u64().unwrap() + 1
    );
    assert_eq!(
        rest[0].1["delta"], "think about it.",
        "what low left out after it"
    );
    let output_id = full
        .iter()
        .find(|(_, v)| v["type"] == "tool_output")
        .unwrap()
        .0
        .clone()
        .unwrap();
    let mut e = stream(&c, "/v1/sessions/ses_a/events?detail=low", Some(&output_id)).await;
    assert_eq!(until(&mut e, "done").await[0].1["type"], "permission");
    w.stop().await;
}

/// L7 with the clock: text that nothing follows comes when its half
/// second is up, and a prompt sent again when a stream opens passes
/// through a low stream as it does a full one.
#[tokio::test(flavor = "multi_thread")]
async fn held_text_comes_in_time_and_open_prompts_are_sent_again() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    let tap = w.tap("ses_a").await;
    let (_p, c) = w.phone(&[("ses_a", Scope::Control)]).await;
    let mut e = stream(&c, "/v1/sessions/ses_a/events?detail=low", None).await;
    assert!(w.hub.sync().await);
    tap.turn_start(&Origin::terminal(), None);
    assert_eq!(next(&mut e).await.1["type"], "turn_start");
    let started = std::time::Instant::now();
    tap.push(json!({"type": "text", "delta": "a"}));
    tap.push(json!({"type": "text", "delta": "b"}));
    let (_, v) = next(&mut e).await;
    assert_eq!(
        (v["type"].clone(), v["delta"].clone()),
        (json!("text"), json!("ab"))
    );
    let took = started.elapsed();
    assert!(
        took >= std::time::Duration::from_millis(400) && took < WAIT / 2,
        "{took:?}"
    );
    // An open prompt, to a low stream that starts after it.
    tap.push(
        json!({"type": "permission", "id": "p9", "action": "edit", "resources": [], "title": "t",
                    "save": [], "diff": lines(100)}),
    );
    let (id, v) = next(&mut e).await;
    assert_eq!(v["type"], "permission");
    let mut late = stream(&c, "/v1/sessions/ses_a/events?detail=low", id.as_deref()).await;
    let (again, v) = next(&mut late).await;
    assert_eq!(
        (again, v["id"].clone(), v["diff"].clone()),
        (None, json!("p9"), json!(lines(100)))
    );
    w.stop().await;
}

/// `GET /v1/events?detail=low`: every granted session's events, trimmed,
/// each session's text and thinking kept apart.
#[tokio::test(flavor = "multi_thread")]
async fn the_machines_stream_is_trimmed_per_session() {
    let w = W::start(instant()).await;
    for s in ["ses_a", "ses_b", "ses_c"] {
        w.stored(s);
    }
    let (a, b, other) = (
        w.tap("ses_a").await,
        w.tap("ses_b").await,
        w.tap("ses_c").await,
    );
    let (_p, c) = w
        .phone(&[("ses_a", Scope::Watch), ("ses_b", Scope::Control)])
        .await;
    let mut low = stream(&c, "/v1/events?detail=low", None).await;
    let mut full = stream(&c, "/v1/events", None).await;
    assert_eq!((low.status, full.status), (200, 200));
    // Subscribed before anything is sent.
    for t in [&a, &b] {
        t.push(json!({"type": "notice", "message": "ready"}));
    }
    for e in [&mut low, &mut full] {
        until(e, "notice").await;
        until(e, "notice").await;
    }
    other.push(json!({"type": "text", "delta": "not theirs"}));
    a.push(json!({"type": "reasoning", "delta": "a thinks"}));
    b.push(json!({"type": "reasoning", "delta": "b thinks"}));
    a.push(json!({"type": "text", "delta": "A1"}));
    b.push(json!({"type": "text", "delta": "B1"}));
    a.push(json!({"type": "text", "delta": "A2"}));
    b.push(json!({"type": "tool_output", "id": "c", "delta": "noise"}));
    b.push(json!({"type": "text", "delta": "B2"}));
    a.push(json!({"type": "notice", "message": "end a"}));
    b.push(json!({"type": "notice", "message": "end b"}));
    let mut got = vec![];
    while got
        .iter()
        .filter(|(_, v): &&(Option<String>, Value)| v["type"] == "notice")
        .count()
        < 2
    {
        got.push(next(&mut low).await);
    }
    let of = |s: &str| -> Vec<(String, Value)> {
        got.iter()
            .filter(|(_, v)| v["session"] == s)
            .map(|(_, v)| (v["type"].as_str().unwrap().to_string(), v["delta"].clone()))
            .collect()
    };
    let want = |x: &str| {
        vec![
            ("reasoning_start".to_string(), Value::Null),
            ("text".to_string(), json!(format!("{x}1{x}2"))),
            ("notice".to_string(), Value::Null),
        ]
    };
    assert_eq!(of("ses_a"), want("A"));
    assert_eq!(of("ses_b"), want("B"));
    assert!(of("ses_c").is_empty());
    let mut n = 0;
    while n < 2 {
        let (_, v) = next(&mut full).await;
        assert_ne!(v["session"], "ses_c");
        assert_ne!(v["type"], "reasoning_start");
        n += usize::from(v["message"].as_str().is_some_and(|m| m.starts_with("end")));
    }
    w.stop().await;
}

/// L2 and S2: `detail` is `low` or left out, on each route that takes it,
/// and a session without a grant is 404 whatever is asked of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_bad_detail_is_refused_and_no_grant_is_not_found() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    w.stored("ses_b");
    w.append("ses_b", result("c1", "secret", false));
    let _tap = w.tap("ses_a").await;
    let (_p, c) = w.phone(&[("ses_a", Scope::Watch)]).await;
    for path in [
        "/v1/events?detail=high",
        "/v1/sessions/ses_a?detail=",
        "/v1/sessions/ses_a?media=meta&detail=LOW",
        "/v1/sessions/ses_a/messages?detail=full",
        "/v1/sessions/ses_a/events?detail=low2",
    ] {
        let r = get(&c, path).await;
        assert_eq!(
            (r.status, r.body["error"]["code"].clone()),
            (400, json!("bad_request")),
            "{path}"
        );
    }
    for path in [
        "/v1/sessions/ses_b?detail=low",
        "/v1/sessions/ses_b?limit=1",
        "/v1/sessions/ses_b?detail=bad",
        "/v1/sessions/ses_b/messages?detail=low",
        "/v1/sessions/ses_b/events?detail=low",
        "/v1/sessions/ses_b/tools/c1/output",
        "/v1/sessions/ses_b/tools/c1/output?offset=x",
        "/v1/sessions/ses_a/tools/c1/output?child=ses_b",
        "/v1/sessions/nope/tools/c1/output",
    ] {
        let r = get(&c, path).await;
        assert_eq!(
            (r.status, r.body["error"]["code"].clone()),
            (404, json!("not_found")),
            "{path}"
        );
        assert!(!r.body.to_string().contains("secret"));
    }
    let f = get(&c, "/v1/machine").await.body["features"].clone();
    for name in ["detail_low", "tool_output", "snapshot_limit"] {
        assert!(f.as_array().unwrap().contains(&json!(name)), "{f}");
    }
    assert!(
        !f.as_array().unwrap().contains(&json!("compression")),
        "not built yet"
    );
    w.stop().await;
}

/// L11, L12: a finished call's whole output, from the stored history, in
/// pages at whole characters; for a closed session and a held one, with
/// any grant.
#[tokio::test(flavor = "multi_thread")]
async fn a_stored_result_comes_in_pages() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    // 150,000 bytes of 3- and 4-byte characters and newlines.
    let text: String = (0..15_000)
        .map(|i| format!("{i:04}€🦀\n"))
        .collect::<String>()[..]
        .to_string();
    assert!(text.len() > 2 * JOB_PAGE);
    w.append("ses_a", Message::user("go"));
    w.append("ses_a", assistant(vec![Part::text("ok")]));
    w.append("ses_a", result("c1", &text, false));
    w.append("ses_a", result("call/with space", "odd id", true));
    w.append("ses_a", result("empty", "", false));
    let (_p, c) = w.phone(&[("ses_a", Scope::Watch)]).await;
    let read_all = |path: String| {
        let c = c.clone();
        async move {
            let (mut out, mut offset, mut pages) = (String::new(), 0u64, 0);
            loop {
                let r = get(&c, &format!("{path}?offset={offset}")).await;
                assert_eq!(r.status, 200, "{}", r.body);
                let b = &r.body;
                assert_eq!(b["offset"], offset);
                let page = b["output"].as_str().unwrap();
                assert!(page.len() <= JOB_PAGE);
                assert_eq!(b["next"].as_u64().unwrap(), offset + page.len() as u64);
                assert_eq!(
                    (b["running"].clone(), b["error"].clone()),
                    (json!(false), json!(false))
                );
                out.push_str(page);
                offset = b["next"].as_u64().unwrap();
                pages += 1;
                if b["more"] == json!(false) {
                    return (out, pages);
                }
            }
        }
    };
    let (out, pages) = read_all("/v1/sessions/ses_a/tools/c1/output".into()).await;
    assert_eq!(out, text);
    assert_eq!(
        pages,
        text.len().div_ceil(JOB_PAGE - 3).max(3),
        "{pages} pages"
    );
    // No offset is 0; one inside a character starts at the next; one at or
    // past the end is empty.
    let r = get(&c, "/v1/sessions/ses_a/tools/c1/output").await.body;
    assert_eq!(r["offset"], 0);
    assert!(text.starts_with(r["output"].as_str().unwrap()));
    assert_eq!(r["more"], json!(true));
    let r = get(&c, "/v1/sessions/ses_a/tools/c1/output?offset=5")
        .await
        .body;
    assert_eq!(r["offset"], 7, "after the euro sign");
    assert!(r["output"].as_str().unwrap().starts_with("🦀\n0001"));
    for offset in [text.len() as u64, u64::MAX] {
        let r = get(
            &c,
            &format!("/v1/sessions/ses_a/tools/c1/output?offset={offset}"),
        )
        .await
        .body;
        assert_eq!(
            r,
            json!({"output": "", "offset": text.len(), "next": text.len(), "more": false,
                   "running": false, "error": false})
        );
    }
    // An id with characters a path can't hold, escaped; and an error's flag.
    let r = get(&c, "/v1/sessions/ses_a/tools/call%2Fwith%20space/output").await;
    assert_eq!(
        (r.status, r.body["output"].clone(), r.body["error"].clone()),
        (200, json!("odd id"), json!(true))
    );
    let r = get(&c, "/v1/sessions/ses_a/tools/empty/output").await.body;
    assert_eq!(
        (r["output"].clone(), r["more"].clone()),
        (json!(""), json!(false))
    );
    for path in [
        "/v1/sessions/ses_a/tools/c1/output?offset=-1",
        "/v1/sessions/ses_a/tools/c1/output?offset=1.5",
        "/v1/sessions/ses_a/tools/c1/output?offset=",
    ] {
        assert_eq!(get(&c, path).await.status, 400, "{path}");
    }
    for path in [
        "/v1/sessions/ses_a/tools/nope/output",
        "/v1/sessions/ses_a/tools/c1",
        "/v1/sessions/ses_a/tools/c1/output/more",
        "/v1/sessions/ses_a/tools/%zz/output",
        "/v1/sessions/ses_a/tools/%ff/output",
        "/v1/sessions/ses_a/tools/a%00b/output",
        "/v1/sessions/ses_a/tools/c1/output?child=..%2F",
        "/v1/sessions/ses_a/tools/c1/output?child=ses_a",
    ] {
        assert_eq!(get(&c, path).await.status, 404, "{path}");
    }
    let long = "i".repeat(super::output::MAX_CALL_ID + 1);
    assert_eq!(
        get(&c, &format!("/v1/sessions/ses_a/tools/{long}/output"))
            .await
            .status,
        404
    );
    // Held and idle: still from the history.
    let _tap = w.tap("ses_a").await;
    let (again, _) = read_all("/v1/sessions/ses_a/tools/c1/output".into()).await;
    assert_eq!(again, text);
    assert_eq!(
        get(&c, "/v1/sessions/ses_a/tools/nope/output").await.status,
        404
    );
    w.stop().await;
}

/// L13: a running call gives what it has streamed; its result, once it
/// ends, replaces that; and the running turn's call wins over an older
/// one with its id.
#[tokio::test(flavor = "multi_thread")]
async fn a_running_calls_output_then_its_result() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    w.append("ses_a", result("c1", "an older call with this id", false));
    let tap = w.tap("ses_a").await;
    let (_p, c) = w.phone(&[("ses_a", Scope::Control)]).await;
    let path = "/v1/sessions/ses_a/tools/c1/output";
    assert_eq!(
        get(&c, path).await.body["output"],
        "an older call with this id"
    );
    tap.turn_start(&Origin::terminal(), Some("run it"));
    tap.push(
        json!({"type": "tool_start", "id": "c1", "name": "shell", "input": {"command": "make"}}),
    );
    tap.push(json!({"type": "tool_start", "id": "c2", "name": "shell", "input": {"command": "x"}}));
    assert!(w.hub.sync().await);
    // Started, nothing out yet.
    assert_eq!(
        get(&c, path).await.body,
        json!({"output": "", "offset": 0, "next": 0, "more": false, "running": true, "error": null})
    );
    let mut streamed = String::new();
    for i in 0..30_000 {
        let d = format!("cc -c file{i}.c é\n");
        streamed.push_str(&d);
        tap.push(json!({"type": "tool_output", "id": "c1", "delta": d}));
        if i == 100 {
            tap.push(json!({"type": "tool_output", "id": "c2", "delta": "the other call's"}));
        }
    }
    assert!(streamed.len() > 5 * JOB_PAGE);
    assert!(w.hub.sync().await);
    let (mut out, mut offset) = (String::new(), 0);
    loop {
        let b = get(&c, &format!("{path}?offset={offset}")).await.body;
        assert_eq!(
            (b["running"].clone(), b["error"].clone()),
            (json!(true), Value::Null),
            "{b}"
        );
        out.push_str(b["output"].as_str().unwrap());
        offset = b["next"].as_u64().unwrap();
        if b["more"] == json!(false) {
            break;
        }
    }
    assert_eq!(out, streamed);
    assert_eq!(
        get(&c, "/v1/sessions/ses_a/tools/c2/output").await.body["output"],
        "the other call's"
    );
    // More comes: the next page from where it stopped.
    tap.push(json!({"type": "tool_output", "id": "c1", "delta": "ld -o app\n"}));
    assert!(w.hub.sync().await);
    let b = get(&c, &format!("{path}?offset={offset}")).await.body;
    assert_eq!(
        (b["output"].clone(), b["running"].clone()),
        (json!("ld -o app\n"), json!(true))
    );
    // It ends: its result, from 0, not what streamed.
    tap.push(json!({"type": "tool_end", "id": "c1", "name": "shell", "output": "exit 2\nmake: failed", "error": true}));
    assert!(w.hub.sync().await);
    assert_eq!(
        get(&c, path).await.body,
        json!({"output": "exit 2\nmake: failed", "offset": 0, "next": 19, "more": false,
               "running": false, "error": true})
    );
    let b = get(&c, &format!("{path}?offset={offset}")).await.body;
    assert_eq!(
        (b["output"].clone(), b["offset"].clone()),
        (json!(""), json!(19)),
        "past its end"
    );
    // A call the turn doesn't have: the history's, or nothing.
    assert_eq!(
        get(&c, "/v1/sessions/ses_a/tools/c9/output").await.status,
        404
    );
    // The turn ends and is stored: the same answer, from the history.
    let last = w.append("ses_a", result("c1", "exit 2\nmake: failed", true));
    tap.mirror().unwrap().done(None, json!({}), last, None);
    tap.idle();
    assert!(w.hub.sync().await);
    let b = get(&c, path).await.body;
    assert_eq!(
        (
            b["output"].clone(),
            b["running"].clone(),
            b["error"].clone()
        ),
        (json!("exit 2\nmake: failed"), json!(false), json!(true))
    );
    w.stop().await;
}

/// L13's edge: a running turn over the buffer's limit no longer has the
/// start of what a call streamed. The page says where its text starts,
/// and offsets still count from the output's beginning.
#[tokio::test(flavor = "multi_thread")]
async fn a_very_large_turn_keeps_the_end_of_what_streamed() {
    let w = W::start(Limits {
        turn_bytes: 48 * 1024,
        event_bytes: 4096,
        ..instant()
    })
    .await;
    w.stored("ses_a");
    let tap = w.tap("ses_a").await;
    let (_p, c) = w.phone(&[("ses_a", Scope::Watch)]).await;
    tap.turn_start(&Origin::terminal(), None);
    tap.push(json!({"type": "tool_start", "id": "c1", "name": "shell", "input": {}}));
    let mut streamed = String::new();
    for i in 0..4000 {
        let d = format!("row {i:05} {}\n", "·".repeat(20));
        streamed.push_str(&d);
        tap.push(json!({"type": "tool_output", "id": "c1", "delta": d}));
    }
    assert!(w.hub.sync().await);
    let b = get(&c, "/v1/sessions/ses_a/tools/c1/output").await.body;
    let from = b["offset"].as_u64().unwrap() as usize;
    assert!(from > 0 && from < streamed.len(), "{from}");
    assert_eq!(b["running"], json!(true));
    let (mut out, mut offset) = (String::new(), 0);
    loop {
        let b = get(
            &c,
            &format!("/v1/sessions/ses_a/tools/c1/output?offset={offset}"),
        )
        .await
        .body;
        out.push_str(b["output"].as_str().unwrap());
        offset = b["next"].as_u64().unwrap();
        if b["more"] == json!(false) {
            break;
        }
    }
    assert_eq!(out, &streamed[from..]);
    assert_eq!(offset as usize, streamed.len());
    w.stop().await;
}

/// L14 and its security case: a subagent's call is read through its
/// parent's grant with `child`, at any depth; a session that isn't under
/// the granted one is never reached, whatever its id; an undone turn's
/// call is gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_subagents_call_is_named_by_its_session_and_checked() {
    let w = W::start(instant()).await;
    for s in ["ses_a", "ses_other"] {
        w.stored(s);
    }
    child(&w, "ses_sub", "ses_a");
    child(&w, "ses_deep", "ses_sub");
    child(&w, "ses_theirs", "ses_other");
    w.append("ses_a", result("c1", "the parent's own", false));
    w.append("ses_sub", result("c1", "the subagent's", false));
    w.append("ses_deep", result("c1", "the subagent's subagent's", false));
    w.append("ses_other", result("c1", "another session's secret", false));
    w.append(
        "ses_theirs",
        result("c1", "another subagent's secret", false),
    );
    let (_p, c) = w.phone(&[("ses_a", Scope::Watch)]).await;
    let at = |q: &str| format!("/v1/sessions/ses_a/tools/c1/output{q}");
    assert_eq!(get(&c, &at("")).await.body["output"], "the parent's own");
    assert_eq!(
        get(&c, &at("?child=ses_sub")).await.body["output"],
        "the subagent's"
    );
    assert_eq!(
        get(&c, &at("?offset=4&child=ses_deep")).await.body["output"],
        "subagent's subagent's"
    );
    for q in [
        "?child=ses_other",
        "?child=ses_theirs",
        "?child=ses_a",
        "?child=nope",
        "?child=",
        "?child=*",
    ] {
        let r = get(&c, &at(q)).await;
        assert_eq!(r.status, 404, "{q}: {}", r.body);
        assert!(!r.body.to_string().contains("secret"), "{q}");
    }
    // The other way round, a child's grant doesn't reach its parent's.
    let (_q, sub) = w.phone(&[("ses_sub", Scope::Control)]).await;
    assert_eq!(
        get(&sub, "/v1/sessions/ses_sub/tools/c1/output").await.body["output"],
        "the subagent's"
    );
    assert_eq!(
        get(&sub, "/v1/sessions/ses_sub/tools/c1/output?child=ses_a")
            .await
            .status,
        404
    );
    assert_eq!(
        get(&sub, "/v1/sessions/ses_sub/tools/c1/output?child=ses_deep")
            .await
            .status,
        200
    );
    // A running subagent's call, from the turn's events.
    let tap = w.tap("ses_a").await;
    tap.turn_start(&Origin::terminal(), None);
    tap.push(json!({"type": "tool_start", "id": "c7", "name": "read", "input": {}, "session": "ses_sub"}));
    tap.push(json!({"type": "tool_output", "id": "c7", "delta": "reading…", "session": "ses_sub"}));
    assert!(w.hub.sync().await);
    let b = get(&c, "/v1/sessions/ses_a/tools/c7/output?child=ses_sub")
        .await
        .body;
    assert_eq!(
        (b["output"].clone(), b["running"].clone()),
        (json!("reading…"), json!(true))
    );
    assert_eq!(
        get(&c, "/v1/sessions/ses_a/tools/c7/output").await.status,
        404,
        "not the session's own"
    );
    assert_eq!(
        get(&c, "/v1/sessions/ses_a/tools/c7/output?child=ses_deep")
            .await
            .status,
        404
    );
    tap.idle();
    // Undone: the turn's records are hidden, and so is its call.
    let db = w.sessions();
    let from = db
        .append(
            "ses_other",
            &crate::store::Record::Message {
                message: Message::user("try"),
            },
        )
        .unwrap();
    db.append(
        "ses_other",
        &crate::store::Record::Message {
            message: result("gone", "undone output", false),
        },
    )
    .unwrap();
    let (_r, o) = w.phone(&[("ses_other", Scope::Control)]).await;
    assert_eq!(
        get(&o, "/v1/sessions/ses_other/tools/gone/output")
            .await
            .status,
        200
    );
    db.append(
        "ses_other",
        &crate::store::Record::Revert {
            from_seq: from,
            after: String::new(),
        },
    )
    .unwrap();
    assert_eq!(
        get(&o, "/v1/sessions/ses_other/tools/gone/output")
            .await
            .status,
        404
    );
    assert_eq!(
        get(&o, "/v1/sessions/ses_other/tools/c1/output")
            .await
            .status,
        200,
        "before it: still there"
    );
    w.stop().await;
}

/// L15–L17: the newest N messages with `more`, the cursor the same
/// whatever the limit, and `limit`, `media=meta` and `detail=low` in any
/// combination, on a closed session and a held one.
#[tokio::test(flavor = "multi_thread")]
async fn a_snapshot_takes_a_limit_and_low_detail() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    let big = lines(200);
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let mut seqs = vec![];
    seqs.push(w.append("ses_a", Message::user("one")));
    seqs.push(w.append(
        "ses_a",
        assistant(vec![
            Part::Reasoning(Reasoning {
                text: "weighing it".into(),
                meta: None,
            }),
            Part::text("Reading."),
            Part::ToolCall {
                id: "c1".into(),
                name: "read".into(),
                input: json!({"path": "a"}),
                meta: None,
            },
        ]),
    ));
    seqs.push(w.append(
        "ses_a",
        Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "c1".into(),
                name: "read".into(),
                content: big.clone(),
                is_error: false,
                media: vec![codesmith_ai::Media::base64("image/png", png)],
            }],
        },
    ));
    seqs.push(w.append("ses_a", assistant(vec![Part::text("Done.")])));
    seqs.push(w.append("ses_a", Message::user("two")));
    seqs.push(w.append("ses_a", assistant(vec![Part::text("Yes.")])));
    let (_p, c) = w.phone(&[("ses_a", Scope::Watch)]).await;
    let all = get(&c, "/v1/sessions/ses_a").await.body;
    assert_eq!(all["messages"].as_array().unwrap().len(), 6);
    assert!(all.get("more").is_none(), "only with a limit");
    assert_eq!(all["seqs"], json!(seqs));
    let check = |held: bool| {
        let (c, all, seqs, big) = (c.clone(), all.clone(), seqs.clone(), big.clone());
        async move {
            let all = if held {
                get(&c, "/v1/sessions/ses_a").await.body
            } else {
                all
            };
            for (n, len) in [(0, 0), (1, 1), (3, 3), (6, 6), (7, 6), (500, 6)] {
                let s = get(&c, &format!("/v1/sessions/ses_a?limit={n}")).await;
                assert_eq!(s.status, 200, "{}", s.body);
                let b = s.body;
                assert_eq!(
                    b["messages"],
                    json!(all["messages"].as_array().unwrap()[6 - len..]),
                    "limit {n}"
                );
                assert_eq!(b["seqs"], json!(seqs[6 - len..]), "limit {n}");
                assert_eq!(b["more"], json!(len < 6), "limit {n}");
                for k in [
                    "epoch",
                    "events_seq",
                    "turn",
                    "last_seq",
                    "busy",
                    "owner",
                    "title",
                    "scope",
                ] {
                    assert_eq!(b[k], all[k], "limit {n}: {k}");
                }
            }
            // Paging back from a limited snapshot reaches the rest.
            let b = get(&c, "/v1/sessions/ses_a?limit=2").await.body;
            let older = get(
                &c,
                &format!("/v1/sessions/ses_a/messages?before={}", b["seqs"][0]),
            )
            .await
            .body;
            assert_eq!(
                older["messages"],
                json!(all["messages"].as_array().unwrap()[..4])
            );
            // Low detail: the result cut, the reasoning sized, the rest whole.
            for q in [
                "?detail=low",
                "?detail=low&limit=500",
                "?limit=6&detail=low",
            ] {
                let b = get(&c, &format!("/v1/sessions/ses_a{q}")).await.body;
                assert_eq!(
                    b["messages"][1]["parts"][0],
                    json!({"type": "reasoning", "data": {"bytes": 11}}),
                    "{q}"
                );
                assert_eq!(
                    b["messages"][1]["parts"][1], all["messages"][1]["parts"][1],
                    "{q}"
                );
                assert_eq!(
                    b["messages"][1]["parts"][2], all["messages"][1]["parts"][2],
                    "{q}"
                );
                let r = &b["messages"][2]["parts"][0]["data"];
                assert_eq!(r["content"], cut(&big).unwrap(), "{q}");
                assert_eq!(
                    (r["truncated"].clone(), r["full_bytes"].clone()),
                    (json!(true), json!(big.len())),
                    "{q}"
                );
                assert_eq!(
                    r["media"], all["messages"][2]["parts"][0]["data"]["media"],
                    "{q}: its image, carried"
                );
                assert_eq!(b["seqs"], all["seqs"], "{q}");
            }
            // All three, in each order: the image described too.
            for q in [
                "?limit=4&media=meta&detail=low",
                "?detail=low&limit=4&media=meta",
                "?media=meta&detail=low&limit=4",
            ] {
                let b = get(&c, &format!("/v1/sessions/ses_a{q}")).await.body;
                assert_eq!(b["messages"].as_array().unwrap().len(), 4, "{q}");
                assert_eq!(b["more"], json!(true), "{q}");
                let r = &b["messages"][0]["parts"][0]["data"];
                assert_eq!(r["truncated"], json!(true), "{q}");
                assert_eq!(
                    r["media"][0]["ref"],
                    json!(format!("{}/0/0", seqs[2])),
                    "{q}"
                );
                assert!(!b.to_string().contains(png), "{q}");
                assert!(b.to_string().len() < 6000, "{q}: {}", b.to_string().len());
            }
            // `/messages` in low detail, with its own limit and paging.
            let m = get(
                &c,
                &format!(
                    "/v1/sessions/ses_a/messages?detail=low&limit=2&before={}",
                    seqs[3]
                ),
            )
            .await
            .body;
            assert_eq!(m["seqs"], json!(seqs[1..3]));
            assert_eq!(m["messages"][0]["parts"][0]["data"], json!({"bytes": 11}));
            assert_eq!(
                m["messages"][1]["parts"][0]["data"]["full_bytes"],
                json!(big.len())
            );
            assert_eq!(m["more"], json!(true));
            let m = get(&c, "/v1/sessions/ses_a/messages?limit=3").await.body;
            assert_eq!(
                m["messages"],
                json!(all["messages"].as_array().unwrap()[3..]),
                "full without detail"
            );
            // The result's whole text is at the output route.
            let o = get(&c, "/v1/sessions/ses_a/tools/c1/output").await.body;
            assert_eq!(o["output"], big);
            for bad in [
                "limit=501",
                "limit=-1",
                "limit=",
                "limit=x",
                "limit=1.0",
                "limit=0010",
                "limit=+1",
                "limit=%31",
            ] {
                let r = get(&c, &format!("/v1/sessions/ses_a?{bad}")).await;
                assert_eq!(
                    (r.status, r.body["error"]["code"].clone()),
                    (400, json!("bad_request")),
                    "{bad}"
                );
            }
        }
    };
    check(false).await;
    // Held, with a turn running: the limit and the detail don't move the
    // cursor, and the turn still comes from the stream.
    let tap = w.tap("ses_a").await;
    tap.turn_start(&Origin::terminal(), Some("three"));
    tap.push(json!({"type": "text", "delta": "Working"}));
    assert!(w.hub.sync().await);
    check(true).await;
    let b = get(&c, "/v1/sessions/ses_a?limit=0&detail=low").await.body;
    assert_eq!(
        (b["messages"].clone(), b["more"].clone(), b["busy"].clone()),
        (json!([]), json!(true), json!(true))
    );
    assert!(b["turn"]["id"].is_string());
    let cursor = format!("{}:{}", b["epoch"].as_str().unwrap(), b["events_seq"]);
    let mut e = stream(&c, "/v1/sessions/ses_a/events?detail=low", Some(&cursor)).await;
    tap.push(json!({"type": "notice", "message": "n"}));
    let got = until(&mut e, "notice").await;
    let kinds: Vec<&str> = got
        .iter()
        .map(|(_, v)| v["type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["turn_start", "user_message", "text", "notice"]);
    w.stop().await;
}

/// L16 for a turn too large to replay: its `partial` is cut like the
/// stored history, and a phone that asked for full detail gets it whole.
#[tokio::test(flavor = "multi_thread")]
async fn a_partial_turn_is_trimmed_in_low_detail() {
    let w = W::start(Limits {
        turn_bytes: 64 * 1024,
        event_bytes: 32 * 1024,
        ..instant()
    })
    .await;
    w.stored("ses_a");
    let tap = w.tap("ses_a").await;
    let (_p, c) = w.phone(&[("ses_a", Scope::Watch)]).await;
    tap.turn_start(&Origin::terminal(), Some("big"));
    tap.push(json!({"type": "reasoning", "delta": "x".repeat(900)}));
    let out = lines(1500);
    for i in 0..12 {
        tap.push(json!({"type": "tool_start", "id": format!("c{i}"), "name": "read", "input": {}}));
        tap.push(json!({"type": "tool_end", "id": format!("c{i}"), "name": "read", "output": out, "error": false}));
    }
    assert!(w.hub.sync().await);
    let full = get(&c, "/v1/sessions/ses_a").await.body;
    let low = get(&c, "/v1/sessions/ses_a?detail=low&limit=0").await.body;
    assert_eq!(full["turn"]["partial_seq"], low["turn"]["partial_seq"]);
    let results = |v: &Value| -> Vec<Value> {
        v["turn"]["partial"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["parts"].as_array().unwrap().clone())
            .filter(|p| p["type"] == "tool_result")
            .map(|p| p["data"].clone())
            .collect()
    };
    let (f, l) = (results(&full), results(&low));
    assert_eq!((f.len(), l.len()), (12, 12));
    for (f, l) in f.iter().zip(&l) {
        assert_eq!(f["content"], out);
        assert!(f.get("truncated").is_none());
        assert_eq!(l["content"], cut(&out).unwrap());
        assert_eq!(l["full_bytes"], json!(out.len()));
        assert!(l["content"].as_str().unwrap().len() < 2 * CUT_SIDE + 64);
    }
    let thinking = |v: &Value| v["turn"]["partial"][1]["parts"][0].clone();
    assert_eq!(thinking(&full)["data"], "x".repeat(900));
    assert_eq!(
        thinking(&low),
        json!({"type": "reasoning", "data": {"bytes": 900}})
    );
    assert!(low.to_string().len() * 4 < full.to_string().len());
    w.stop().await;
}

/// Stress: a turn of thousands of events to several low and full
/// followers at once. Each low one gets the same trimmed stream, a
/// fraction of the full one's size, in order.
#[tokio::test(flavor = "multi_thread")]
async fn many_followers_of_a_long_turn_in_both_details() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    let tap = w.tap("ses_a").await;
    let (_p, c) = w.phone(&[("ses_a", Scope::Watch)]).await;
    let mut lows = vec![];
    for _ in 0..4 {
        lows.push(stream(&c, "/v1/sessions/ses_a/events?detail=low", None).await);
    }
    let mut full = stream(&c, "/v1/sessions/ses_a/events", None).await;
    assert!(w.hub.sync().await);
    tap.turn_start(&Origin::terminal(), Some("go"));
    for i in 0..300 {
        tap.push(json!({"type": "reasoning", "delta": "r"}));
        tap.push(json!({"type": "tool_start", "id": format!("c{i}"), "name": "shell", "input": {"n": i}}));
        for _ in 0..10 {
            tap.push(
                json!({"type": "tool_output", "id": format!("c{i}"), "delta": "some output\n"}),
            );
        }
        tap.push(
            json!({"type": "tool_end", "id": format!("c{i}"), "name": "shell",
                        "output": "some output\n".repeat(10), "error": false}),
        );
    }
    tap.mirror().unwrap().done(None, json!({}), 0, None);
    let full = until(&mut full, "done").await;
    assert_eq!(full.len(), 2 + 300 * 13 + 1);
    let mut first: Option<Vec<Value>> = None;
    for mut e in lows {
        let got: Vec<Value> = until(&mut e, "done")
            .await
            .into_iter()
            .map(|(_, v)| v)
            .collect();
        assert_eq!(got.len(), 2 + 300 * 3 + 1);
        let mut prev = 0;
        for v in &got {
            let seq = v["seq"].as_u64().unwrap();
            assert!(seq > prev);
            prev = seq;
        }
        match &first {
            None => first = Some(got),
            Some(f) => assert_eq!(&got, f),
        }
    }
    w.stop().await;
}

/// The low stream's events, the output route's body and a limited
/// snapshot match the published schema.
#[tokio::test(flavor = "multi_thread")]
async fn low_detail_matches_the_published_schema() {
    let schema: Value =
        serde_json::from_str(include_str!("../../../../docs/remote-protocol.schema.json")).unwrap();
    let defs = &schema["$defs"];
    let has = |def: &Value, v: &Value, what: &str| {
        for k in def["required"].as_array().into_iter().flatten() {
            assert!(v.get(k.as_str().unwrap()).is_some(), "{what}: {k} in {v}");
        }
        for (k, p) in def["properties"].as_object().into_iter().flatten() {
            let Some(x) = v.get(k) else { continue };
            let types: Vec<&str> = match &p["type"] {
                Value::String(t) => vec![t.as_str()],
                Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                _ => continue,
            };
            let is = match x {
                Value::Null => "null",
                Value::Bool(_) => "boolean",
                Value::Number(_) => "integer",
                Value::String(_) => "string",
                Value::Array(_) => "array",
                Value::Object(_) => "object",
            };
            assert!(types.contains(&is), "{what}: {k} is {is}, not {types:?}");
        }
    };
    let w = W::start(instant()).await;
    w.stored("ses_a");
    w.append("ses_a", Message::user("earlier"));
    w.append("ses_a", result("c0", &lines(100), false));
    let tap = w.tap("ses_a").await;
    let (_p, c) = w.phone(&[("ses_a", Scope::Watch)]).await;
    let mut e = stream(&c, "/v1/sessions/ses_a/events?detail=low", None).await;
    assert!(w.hub.sync().await);
    turn(&tap);
    let mut types = std::collections::BTreeSet::new();
    for (_, ev) in until(&mut e, "done").await {
        has(&defs["envelope"], &ev, "envelope");
        let t = ev["type"].as_str().unwrap().to_string();
        let def = &defs["events"]["properties"][&t];
        // The schema leaves the events serve sends to serve's own docs.
        let serves = matches!(t.as_str(), "child_start" | "child_end" | "child_text");
        assert!(def.is_object() || serves, "{t} is in the schema");
        if def.is_object() {
            has(def, &ev, &t);
        }
        types.insert(t);
    }
    assert!(types.contains("reasoning_start") && types.contains("child_reasoning_start"));
    for path in [
        "/v1/sessions/ses_a/tools/c0/output",
        "/v1/sessions/ses_a/tools/c0/output?offset=99999",
    ] {
        has(&defs["toolOutput"], &get(&c, path).await.body, path);
    }
    tap.turn_start(&Origin::terminal(), None);
    tap.push(json!({"type": "tool_start", "id": "run", "name": "shell", "input": {}}));
    assert!(w.hub.sync().await);
    has(
        &defs["toolOutput"],
        &get(&c, "/v1/sessions/ses_a/tools/run/output").await.body,
        "a running call",
    );
    let s = get(&c, "/v1/sessions/ses_a?limit=1&detail=low&media=meta")
        .await
        .body;
    has(&defs["snapshot"], &s, "a limited snapshot");
    assert!(s["more"].is_boolean());
    let m = get(&c, "/v1/sessions/ses_a/messages?detail=low").await.body;
    has(&defs["messagesPage"], &m, "a low page");
    let f = &defs["machine"]["properties"]["features"]["description"];
    for name in super::routes::FEATURES {
        assert!(
            f.as_str().unwrap().contains(&format!("\"{name}\"")),
            "{name} is described"
        );
    }
    w.stop().await;
}
