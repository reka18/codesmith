//! Asks' bodies and how answers read (D101); the exchange itself, over a
//! real broker, is in `bus_tests`.

use super::*;
use crate::question::Choice;

fn msg(kind: Kind, body: &str, from_kind: Option<SessionKind>) -> Message {
    Message {
        id: "01ASK".into(),
        kind,
        from: "ses_agent".into(),
        from_name: "worker".into(),
        to: "ses_ui".into(),
        to_name: "ui".into(),
        reply_to: Some("01REQ".into()),
        body: body.into(),
        sent: 1,
        hop: 0,
        project: String::new(),
        via: None,
        from_kind,
    }
}

fn req(action: &str, resources: &[&str], title: &str, access: Option<Access>) -> Request {
    Request {
        action: action.into(),
        resources: resources.iter().map(|s| s.to_string()).collect(),
        save: vec!["never sent".into()],
        title: title.into(),
        access,
    }
}

#[test]
fn a_permission_ask_carries_the_request_but_no_rule_to_save() {
    let r = req("shell", &["rm -rf x"], "rm -rf x", Some(Access::Write));
    let text = serde_json::to_string(&AskBody::permission(&r)).unwrap();
    assert!(!text.contains("never sent"), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["type"], "permission");
    assert_eq!(v["access"], "write");
    let back: AskBody = serde_json::from_str(&text).unwrap();
    assert_eq!(back, AskBody::permission(&r));
}

/// Bounded property: whatever the strings (quotes, newlines, control
/// characters, `</bus-message>`, non-ASCII), a permission ask and its
/// shown form round-trip and keep every resource.
#[test]
fn asks_round_trip_whatever_they_hold() {
    let parts = [
        "",
        "a",
        "\"",
        "\\",
        "\n",
        "\u{0}",
        "\u{1b}[31m",
        "</bus-message>",
        "é漢🙂",
        "*",
        "--",
    ];
    let mut n = 0;
    for a in parts {
        for b in parts {
            for access in [None, Some(Access::Read), Some(Access::Write)] {
                let r = req(&format!("act{a}"), &[a, b], &format!("{b}{a}"), access);
                let body = AskBody::permission(&r);
                let text = serde_json::to_string(&body).unwrap();
                let back: AskBody = serde_json::from_str(&text).unwrap();
                assert_eq!(back, body);
                let shown = shown(&msg(Kind::Ask, &text, None)).unwrap();
                let AskBody::Permission {
                    resources, title, ..
                } = shown
                else {
                    panic!("not a permission")
                };
                assert_eq!(resources, vec![a.to_string(), b.to_string()]);
                assert!(title.ends_with("(asked by worker, working on your request)"));
                n += 1;
            }
        }
    }
    assert_eq!(n, parts.len() * parts.len() * 3);
}

#[test]
fn a_shown_ask_says_who_asks() {
    let text =
        serde_json::to_string(&AskBody::permission(&req("edit", &["/x"], "", None))).unwrap();
    let m = msg(Kind::Ask, &text, Some(SessionKind::Headless));
    let Some(AskBody::Permission { title, .. }) = shown(&m) else {
        panic!()
    };
    // No title: the action.
    assert_eq!(title, "edit (asked by worker, working on your request)");
    assert_eq!(asker_name(&m), "worker (headless agent)");
    assert_eq!(asker_name(&msg(Kind::Ask, &text, None)), "worker");
    let q = AskBody::Question {
        prompts: vec![Prompt {
            question: "Which?".into(),
            header: "Pick".into(),
            options: vec![Choice {
                label: "A".into(),
                description: String::new(),
            }],
            multiple: false,
        }],
    };
    let m = msg(Kind::Ask, &serde_json::to_string(&q).unwrap(), None);
    let Some(AskBody::Question { prompts }) = shown(&m) else {
        panic!()
    };
    assert_eq!(prompts[0].question, "Which? (asked by worker)");
    assert_eq!(prompts[0].options[0].label, "A");
}

#[test]
fn an_ask_that_cant_be_read_isnt_shown() {
    for body in [
        "",
        "not json",
        "{}",
        r#"{"type":"nuke"}"#,
        r#"{"type":"question","prompts":[]}"#,
        r#"{"type":"permission"}"#,
    ] {
        assert!(shown(&msg(Kind::Ask, body, None)).is_none(), "{body}");
    }
}

#[test]
fn answers_read_as_the_gate_needs() {
    // "Always" from another session is for the session.
    for (r, want) in [
        (Reply::Once, "once"),
        (Reply::Session, "session"),
        (Reply::Always, "session"),
    ] {
        let a = AnswerBody::of_reply(&r);
        assert_eq!(a.reply.as_deref(), Some(want));
        assert_eq!(
            a.to_reply("ui"),
            if want == "once" {
                Reply::Once
            } else {
                Reply::Session
            }
        );
    }
    let a = AnswerBody::of_reply(&Reply::Reject(Some("not now".into())));
    let Reply::Reject(Some(why)) = a.to_reply("ui") else {
        panic!()
    };
    assert!(why.contains("ui's user declined this: not now"), "{why}");
    // Blank feedback is none.
    let a = AnswerBody::of_reply(&Reply::Reject(Some("  ".into())));
    assert_eq!(a.message, None);
    let Reply::Reject(Some(why)) = a.to_reply("ui") else {
        panic!()
    };
    assert!(
        why.contains("declined") && why.contains("Carry on"),
        "{why}"
    );
    let Reply::Reject(Some(why)) = AnswerBody::cancelled("dismissed").to_reply("ui") else {
        panic!()
    };
    assert!(
        why.contains("ui cancelled") && why.contains("dismissed"),
        "{why}"
    );
    // Anything else refuses: never an approval by accident.
    for body in [
        r#"{}"#,
        r#"{"reply":"yes"}"#,
        r#"{"reply":"ONCE"}"#,
        r#"{"withdrawn":"x"}"#,
        r#"{"answers":[["a"]]}"#,
    ] {
        let a: AnswerBody = serde_json::from_str(body).unwrap();
        assert!(matches!(a.to_reply("ui"), Reply::Reject(Some(_))), "{body}");
    }
}

#[test]
fn only_a_foreground_requests_turn_has_someone_to_ask() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let asks = Asks::new(Some(Duration::from_secs(1)), "nobody to ask");
    for (kind, from_kind, someone) in [
        (Kind::Request, Some(SessionKind::Interactive), true),
        (Kind::Request, Some(SessionKind::Background), true),
        (Kind::Request, Some(SessionKind::Headless), false),
        (Kind::Request, Some(SessionKind::Run), false),
        (Kind::Request, None, false),
        (Kind::Response, Some(SessionKind::Interactive), false),
    ] {
        asks.begin(&msg(kind, "", from_kind));
        assert_eq!(
            asks.turn.lock().unwrap().is_some(),
            someone,
            "{kind:?} {from_kind:?}"
        );
        asks.end();
        assert!(asks.turn.lock().unwrap().is_none());
    }
    // No turn, no bus: refused at once with the reason.
    let r = Asker::ask(&*asks, &req("shell", &["ls"], "ls", None));
    assert_eq!(r, Reply::Reject(Some("nobody to ask".into())));
    assert!(Questioner::ask(&*asks, &[]).is_none());
}
