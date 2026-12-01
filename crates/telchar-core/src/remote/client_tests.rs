//! The reference client's cursor rule for prompts sent again when a stream
//! opens (S6, D71), beyond the app team's fixture: the cases around it,
//! a prompt showing once, and bounded property tests against this
//! machine's own mirror.

use super::*;
use crate::remote::mirror::{Info, Limits, Mirror, Origin, Out};
use rand::{Rng, SeedableRng};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn at(epoch: &str, seq: u64) -> Cursor {
    Cursor {
        epoch: epoch.into(),
        seq,
    }
}

/// A client whose cursor is `c`.
fn following(c: Cursor) -> Transcript {
    Transcript {
        cursor: Some(c),
        ..Default::default()
    }
}

fn permission(epoch: &str, seq: u64, id: &str) -> Value {
    json!({"v": 1, "epoch": epoch, "seq": seq, "session": "ses_a", "turn": "trn_1",
           "ts": 1, "type": "permission", "id": id, "action": "edit",
           "resources": ["a.rs"], "title": "Edit a.rs"})
}

fn question(epoch: &str, seq: u64, id: &str) -> Value {
    json!({"v": 1, "epoch": epoch, "seq": seq, "session": "ses_a", "turn": "trn_1",
           "ts": 1, "type": "question", "id": id, "prompts": [{"question": "Which?"}]})
}

fn event(epoch: &str, seq: u64, body: Value) -> Value {
    let mut e = json!({"v": 1, "epoch": epoch, "seq": seq, "session": "ses_a",
                       "turn": "trn_1", "ts": 1});
    for (k, v) in body.as_object().unwrap() {
        e[k] = v.clone();
    }
    e
}

/// A prompt without a usable id applies without moving the cursor, at,
/// below or above it: none, an empty one, and ones that aren't
/// `<epoch>:<seq>`.
#[test]
fn a_prompt_sent_again_applies_without_moving_the_cursor() {
    let c = at("e1", 5);
    for seq in [0, 1, 4, 5, 6, u64::MAX] {
        for p in [permission("e1", seq, "p1"), question("e1", seq, "q1")] {
            for id in [
                None,
                Some(""),
                Some("e1"),
                Some("e1:"),
                Some(":5"),
                Some("e1:x"),
            ] {
                assert_eq!(
                    observe(Some(&c), id, &p),
                    Verdict::Apply(None),
                    "{id:?} {p}"
                );
                assert_eq!(observe(None, id, &p), Verdict::Apply(None), "{id:?} {p}");
            }
        }
    }
    // Without an epoch in its envelope there's nothing to compare.
    for epoch in [json!(null), json!(""), json!(7)] {
        let mut p = permission("e1", 2, "p1");
        p["epoch"] = epoch;
        assert_eq!(observe(Some(&c), None, &p), Verdict::Apply(None), "{p}");
    }
    // A subagent's prompt is a prompt too (the transcript leaves it out).
    let mut p = permission("e1", 2, "p1");
    p["child"] = json!("ses_child");
    assert_eq!(observe(Some(&c), None, &p), Verdict::Apply(None));
}

/// One from another epoch than the cursor's resets: the machine
/// restarted, so the client reloads.
#[test]
fn a_prompt_sent_again_from_another_epoch_resets() {
    let c = at("e1", 5);
    for p in [permission("e0", 2, "p1"), question("e2", 9, "q1")] {
        assert_eq!(observe(Some(&c), None, &p), Verdict::Reset("epoch".into()));
        assert_eq!(
            observe(Some(&c), Some("garbage"), &p),
            Verdict::Reset("epoch".into())
        );
    }
}

/// Only prompts leave the envelope fallback: any other event without a
/// usable id is still placed by its envelope, and a prompt with its own
/// id follows the cursor like any event (a numbered prompt at or below
/// the cursor is skipped; one from another epoch resets).
#[test]
fn only_a_prompt_without_an_id_leaves_the_envelope_fallback() {
    let c = at("e1", 5);
    for body in [
        json!({"type": "text", "delta": "x"}),
        json!({"type": "prompt_resolved", "id": "p1", "kind": "permission", "reply": "once"}),
        json!({"type": "tool_start", "id": "c1", "name": "shell", "input": {}}),
        json!({"type": "user_message", "text": "hi"}),
        json!({"type": "Permission"}),
        json!({"type": ["permission"]}),
        json!({"kind": "permission"}),
    ] {
        let low = event("e1", 2, body.clone());
        assert_eq!(observe(Some(&c), None, &low), Verdict::Skip, "{body}");
        assert_eq!(observe(Some(&c), Some("e1:x"), &low), Verdict::Skip);
        let high = event("e1", 7, body.clone());
        assert_eq!(
            observe(Some(&c), None, &high),
            Verdict::Apply(Some(at("e1", 7)))
        );
        let other = event("e0", 7, body.clone());
        assert_eq!(
            observe(Some(&c), None, &other),
            Verdict::Reset("epoch".into())
        );
    }
    for p in [permission("e1", 2, "p1"), question("e1", 2, "q1")] {
        assert_eq!(observe(Some(&c), Some("e1:2"), &p), Verdict::Skip);
        assert_eq!(observe(Some(&c), Some("e1:5"), &p), Verdict::Skip);
        assert_eq!(
            observe(Some(&c), Some("e0:9"), &p),
            Verdict::Reset("epoch".into())
        );
        assert_eq!(
            observe(Some(&c), Some("e1:6"), &p),
            Verdict::Apply(Some(at("e1", 6)))
        );
    }
    // A reset is handled first, id or not.
    let reset = json!({"v": 1, "type": "reset", "reason": "gap", "epoch": "e1", "seq": 2});
    assert_eq!(
        observe(Some(&c), None, &reset),
        Verdict::Reset("gap".into())
    );
}

/// The bug (#97): a client that resumes past an open prompt it never
/// showed, as after a partial snapshot (S20) that has no prompt cards,
/// gets it again without an id and shows it. The old rule took the
/// envelope's seq, at or below the cursor, and skipped it.
#[test]
fn a_prompt_the_client_never_showed_comes_back() {
    let mut t = Transcript::default();
    t.load(&json!({"epoch": "e1", "events_seq": 3, "busy": true,
        "turn": {"id": "trn_1", "partial_seq": 9, "partial": [
            {"role": "user", "text": "go", "parts": [{"type": "text", "data": "go"}]}]},
        "messages": []}));
    assert_eq!(t.cursor, Some(at("e1", 9)));
    assert_eq!(
        t.deliver(None, &permission("e1", 6, "perm_1")),
        Verdict::Apply(None)
    );
    assert_eq!(
        t.deliver(None, &question("e1", 8, "q_1")),
        Verdict::Apply(None)
    );
    assert_eq!(t.cursor, Some(at("e1", 9)), "the cursor stays");
    let kinds: Vec<&str> = t
        .items
        .iter()
        .map(|i| i["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["user", "permission", "question"]);
    assert_eq!(t.items[1]["answered"], Value::Null);
    assert_eq!(
        (t.items[2]["status"].clone(), t.items[2]["answers"].clone()),
        (json!("open"), Value::Null)
    );
    // The machine resolves it later, numbered, and the card says so.
    let r = event(
        "e1",
        10,
        json!({"type": "prompt_resolved", "id": "perm_1", "kind": "permission", "reply": "once"}),
    );
    assert!(matches!(
        t.deliver(Some("e1:10"), &r),
        Verdict::Apply(Some(_))
    ));
    assert_eq!(t.items[1]["answered"], "once");
}

/// A prompt shows once, by its id: sent again while open, after this
/// phone answered it, after the machine resolved it, before its numbered
/// event, and with an id in any script. A reload shows it again with this
/// phone's answer.
#[test]
fn a_prompt_shows_once_answered_or_not() {
    for id in ["p1", "perm_é🦀", "", "q\n\"1"] {
        let mut t = following(at("e1", 0));
        let p = permission("e1", 1, id);
        assert!(matches!(
            t.deliver(Some("e1:1"), &p),
            Verdict::Apply(Some(_))
        ));
        let q = question("e1", 2, &format!("{id}q"));
        assert!(matches!(
            t.deliver(Some("e1:2"), &q),
            Verdict::Apply(Some(_))
        ));
        let shown = t.items.clone();
        assert_eq!(shown.len(), 2);
        for _ in 0..3 {
            assert_eq!(t.deliver(None, &p), Verdict::Apply(None));
            assert_eq!(t.deliver(None, &q), Verdict::Apply(None));
        }
        assert_eq!(t.items, shown, "{id:?}: once each");
        // Answered here: it stays answered.
        t.answer(id, json!("once"));
        assert_eq!(t.deliver(None, &p), Verdict::Apply(None));
        assert_eq!(t.items[0]["answered"], "once");
        // Resolved by the machine: it stays resolved, not reopened.
        let r = event(
            "e1",
            3,
            json!({"type": "prompt_resolved", "id": format!("{id}q"), "kind": "question", "reply": [["A"]]}),
        );
        t.deliver(Some("e1:3"), &r);
        assert_eq!(t.deliver(None, &q), Verdict::Apply(None));
        assert_eq!(t.items[1]["status"], "answered");
        assert_eq!(t.items[1]["answers"], json!([["A"]]));
        assert_eq!(t.items.len(), 2);
        assert_eq!(t.cursor, Some(at("e1", 3)));
        // A reload clears the cards; the replay brings them back, and the
        // one answered here has its answer again.
        t.load(&json!({"epoch": "e1", "events_seq": 0, "busy": true,
                       "turn": {"id": "trn_1"}, "messages": []}));
        assert!(t.items.is_empty());
        t.deliver(Some("e1:1"), &p);
        t.deliver(None, &p);
        assert_eq!(t.items.len(), 1);
        assert_eq!(t.items[0]["answered"], "once", "{id:?}");
    }
    // Sent again before its numbered event (a cursor below it): the card
    // shows, and the numbered event still moves the cursor, without a
    // second card.
    let mut t = following(at("e1", 3));
    let p = permission("e1", 4, "p9");
    assert_eq!(t.deliver(None, &p), Verdict::Apply(None));
    assert_eq!(t.cursor, Some(at("e1", 3)));
    assert_eq!(
        t.deliver(Some("e1:4"), &p),
        Verdict::Apply(Some(at("e1", 4)))
    );
    assert_eq!(t.items.len(), 1);
}

/// A subagent's prompt sent again stays out of the session's transcript,
/// as its numbered one does.
#[test]
fn a_subagents_prompt_sent_again_stays_out() {
    let mut t = following(at("e1", 5));
    let mut p = permission("e1", 2, "p1");
    p["child"] = json!("ses_child");
    assert_eq!(t.deliver(None, &p), Verdict::Apply(None));
    assert!(t.items.is_empty());
    assert_eq!(t.cursor, Some(at("e1", 5)));
}

/// Bounded stress: many prompts each sent again many times leave one
/// card each, in the order first shown, and the cursor where it was.
#[test]
fn many_resends_leave_one_card_each() {
    let mut t = following(at("e1", 0));
    let n = 200u64;
    for s in 1..=n {
        let p = permission("e1", s, &format!("p{s}"));
        t.deliver(Some(&format!("e1:{s}")), &p);
    }
    let shown = t.items.clone();
    for round in 0..50u64 {
        for s in 1..=n {
            let s = (s * 7 + round) % n + 1;
            let p = permission("e1", s, &format!("p{s}"));
            assert_eq!(t.deliver(None, &p), Verdict::Apply(None));
        }
    }
    assert_eq!(t.items, shown);
    assert_eq!(t.cursor, Some(at("e1", n)));
}

/// What a client keeps of a stream, to compare two.
fn state(t: &Transcript) -> (Vec<Value>, bool, Option<Cursor>) {
    (t.items.clone(), t.busy, t.cursor.clone())
}

/// One random step of a session's turns, into a mirror. `open` is the
/// prompts the mirror has open.
fn step(rng: &mut rand::rngs::StdRng, m: &Mirror, n: &mut u64, open: &mut Vec<String>) {
    *n += 1;
    let d: String = (0..rng.gen_range(0..5))
        .map(|_| ['a', 'é', '"', '\n', '🦀'][rng.gen_range(0..5)])
        .collect();
    match rng.gen_range(0..12) {
        0..=2 => m.push(json!({"type": "text", "delta": d})),
        3 => m.push(
            json!({"type": "tool_start", "id": format!("c{n}"), "name": "shell",
                          "input": {"command": d}}),
        ),
        4 => m.push(
            json!({"type": "tool_end", "id": format!("c{}", *n - 1), "name": "shell",
                          "output": d, "error": false}),
        ),
        5 | 6 => {
            let id = format!("perm_{n}");
            m.push(json!({"type": "permission", "id": id, "action": "edit",
                          "resources": [d], "title": "t"}));
            open.push(id);
        }
        7 => {
            let id = format!("q_{n}");
            m.push(json!({"type": "question", "id": id, "prompts": [{"question": d}]}));
            open.push(id);
        }
        8 | 9 if !open.is_empty() => {
            let id = open.remove(rng.gen_range(0..open.len()));
            let (kind, reply) = match id.starts_with('q') {
                true => ("question", json!([[d]])),
                false => ("permission", json!("once")),
            };
            m.push(json!({"type": "prompt_resolved", "id": id, "kind": kind, "reply": reply}));
        }
        10 => {
            m.done(None, json!({}), 1, None);
            open.clear();
            m.turn_start(&Origin::terminal(), Some(&d));
        }
        _ => m.push(json!({"type": "notice", "message": d})),
    }
}

/// Bounded property test, against this machine's mirror: a phone that
/// loses its stream at random points and resumes from its cursor gets the
/// open prompts it was sent before again, without an id, each time. It
/// ends with the transcript and cursor of a phone that watched without a
/// break: nothing shown twice, nothing reopened, the cursor never moved
/// by a re-send.
#[test]
fn resuming_with_prompts_sent_again_rebuilds_what_watching_did() {
    let mut rng = rand::rngs::StdRng::seed_from_u64(97);
    let mut resent = 0;
    for round in 0..120 {
        let m = Mirror::new(
            "ses_a",
            "e1",
            Info::default(),
            0,
            Limits {
                merge_window: Duration::ZERO,
                ..Default::default()
            },
        );
        let log = Arc::new(Mutex::new(Vec::<Value>::new()));
        let l = log.clone();
        m.connect(Some(Arc::new(move |_: &str, o: Out| {
            if let Out::Event(e) = o {
                l.lock().unwrap().push(e)
            }
        })));
        let (mut n, mut open) = (0, vec![]);
        m.turn_start(&Origin::terminal(), Some("go"));
        // The phone has the turn's start, so it always has a cursor to
        // resume from.
        let mut phone = Transcript::default();
        let first = log.lock().unwrap()[0].clone();
        phone.deliver(Some(&format!("e1:{}", first["seq"])), &first);
        // Where in the log the phone's live stream reads from; `None`
        // while it's dropped.
        let mut live: Option<usize> = Some(1);
        for _ in 0..rng.gen_range(1..150) {
            step(&mut rng, &m, &mut n, &mut open);
            match rng.gen_range(0..10) {
                // It reads some of what's come.
                0..=5 => {
                    if let Some(from) = live {
                        let got = log.lock().unwrap()[from..].to_vec();
                        let k = rng.gen_range(0..=got.len());
                        for e in &got[..k] {
                            let id = format!("e1:{}", e["seq"]);
                            assert!(matches!(phone.deliver(Some(&id), e), Verdict::Apply(_)));
                        }
                        live = Some(from + k);
                    }
                }
                // The stream drops.
                6 | 7 => live = None,
                // It resumes from its cursor.
                _ => {
                    let c = phone.cursor.clone();
                    let r = m.subscribe(c.as_ref().map(|c| (c.epoch.as_str(), c.seq)));
                    assert!(r.reset.is_none(), "round {round}");
                    for e in &r.events {
                        let id = format!("e1:{}", e["seq"]);
                        assert!(matches!(phone.deliver(Some(&id), e), Verdict::Apply(_)));
                    }
                    let before = phone.cursor.clone();
                    for e in &r.resend {
                        assert_eq!(phone.deliver(None, e), Verdict::Apply(None));
                        resent += 1;
                    }
                    assert_eq!(phone.cursor, before, "round {round}");
                    live = Some(log.lock().unwrap().len());
                }
            }
        }
        // It resumes once more and reads to the end.
        let c = phone.cursor.clone();
        let r = m.subscribe(c.as_ref().map(|c| (c.epoch.as_str(), c.seq)));
        for e in r.events.iter() {
            phone.deliver(Some(&format!("e1:{}", e["seq"])), e);
        }
        for e in &r.resend {
            phone.deliver(None, e);
        }
        let mut watched = Transcript::default();
        for e in log.lock().unwrap().iter() {
            watched.deliver(Some(&format!("e1:{}", e["seq"])), e);
        }
        assert_eq!(state(&phone), state(&watched), "round {round}");
    }
    assert!(resent > 100, "the property sent prompts again: {resent}");
}

/// Bounded property test: re-sends of any prompt already applied, put
/// at random points of a stream, answered here or by the machine or not
/// at all, change nothing: the transcript and the cursor are those of the
/// stream without them.
#[test]
fn prompts_sent_again_anywhere_change_nothing() {
    let mut rng = rand::rngs::StdRng::seed_from_u64(71);
    for round in 0..200 {
        let mut stream = vec![];
        let mut prompts: Vec<Value> = vec![];
        for s in 1..=rng.gen_range(1..80u64) {
            let body = match rng.gen_range(0..6) {
                0 => json!({"type": "permission", "id": format!("perm_{s}"), "action": "edit",
                            "resources": [], "title": "t"}),
                1 => json!({"type": "question", "id": format!("q_{s}"), "prompts": []}),
                2 if !prompts.is_empty() => {
                    let p = &prompts[rng.gen_range(0..prompts.len())];
                    json!({"type": "prompt_resolved", "id": p["id"], "kind": p["type"],
                           "reply": "once"})
                }
                3 => json!({"type": "tool_start", "id": format!("c{s}"), "name": "x", "input": {}}),
                _ => json!({"type": "text", "delta": format!("{s}é")}),
            };
            let e = event("e1", s, body);
            if is_prompt(&e) {
                prompts.push(e.clone());
            }
            stream.push(e);
        }
        // This phone answers some prompts, right after each first shows.
        let answers: Vec<bool> = stream.iter().map(|_| rng.gen_bool(0.3)).collect();
        let run = |resends: bool, rng: &mut rand::rngs::StdRng| {
            let mut t = Transcript::default();
            let mut shown: Vec<&Value> = vec![];
            for (i, e) in stream.iter().enumerate() {
                t.deliver(Some(&format!("e1:{}", e["seq"])), e);
                if is_prompt(e) {
                    shown.push(e);
                    if answers[i] {
                        t.answer(e["id"].as_str().unwrap(), json!("always"));
                    }
                }
                if resends && !shown.is_empty() && rng.gen_bool(0.4) {
                    for _ in 0..rng.gen_range(1..4) {
                        let p = shown[rng.gen_range(0..shown.len())];
                        assert_eq!(t.deliver(None, p), Verdict::Apply(None));
                    }
                }
            }
            state(&t)
        };
        let without = run(false, &mut rng);
        let with = run(true, &mut rng);
        assert_eq!(with, without, "round {round}");
    }
}
