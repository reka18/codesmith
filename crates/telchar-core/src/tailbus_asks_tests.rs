//! Tests for questions over tailbus (D91): the asks a headless session
//! sends, reading answers, and showing a received ask to this session's
//! user.

use super::*;
use crate::permission::{Access, Reply, Request};
use crate::question::{Choice, Prompt};
use crate::tailbus_peer::{Incoming, Kind};
use serde_json::json;

fn req(action: &str, resource: &str) -> Request {
    Request {
        action: action.into(),
        resources: vec![resource.into()],
        save: vec![resource.into()],
        title: "t".into(),
        access: None,
    }
}

#[test]
fn a_permission_ask_offers_once_session_and_reject() {
    let a = permission_ask(&req("edit", "/repo/src/main.rs"), 42);
    assert_eq!(
        a,
        json!({"expires_at": 42, "permission": {"action": "edit", "resource": "/repo/src/main.rs", "offer": ["once", "session", "reject"]}})
    );
    // A shell command goes as the command, verbatim.
    let a = permission_ask(&req("shell", "rm -rf build"), 1);
    assert_eq!(a["permission"]["command"], "rm -rf build");
    assert!(a["permission"].get("resource").is_none());
    let mut r = req("external_directory", "/elsewhere");
    r.access = Some(Access::Write);
    assert_eq!(permission_ask(&r, 1)["permission"]["access"], "write");
}

fn prompt(header: &str, n: usize) -> Prompt {
    Prompt {
        question: "Which?".into(),
        header: header.into(),
        options: (0..n)
            .map(|i| Choice {
                label: format!("o{i}"),
                description: if i == 0 {
                    "first".into()
                } else {
                    String::new()
                },
            })
            .collect(),
        multiple: n == 3,
    }
}

#[test]
fn questions_fit_what_tailbus_takes() {
    let a = questions_ask(&[prompt("Database engine", 2), prompt("Many", 3)], 7);
    assert_eq!(a["expires_at"], 7);
    let q = &a["questions"];
    assert_eq!(q[0]["header"], "Database eng", "cut to 12 characters");
    assert_eq!(
        q[0]["options"],
        json!([{"label": "o0", "description": "first"}, {"label": "o1"}])
    );
    assert!(q[0].get("multiSelect").is_none());
    assert_eq!(q[1]["multiSelect"], true);
    // One option, or more than four: free text.
    for n in [0, 1, 5] {
        assert!(
            questions_ask(&[prompt("h", n)], 1)["questions"][0]
                .get("options")
                .is_none(),
            "{n}"
        );
    }
    // A header cut counts characters, not bytes.
    assert_eq!(
        questions_ask(&[prompt("ééééééééééééé", 2)], 1)["questions"][0]["header"],
        "éééééééééééé"
    );
}

#[test]
fn the_ask_id_comes_from_the_result_text() {
    assert_eq!(
        ask_id("Sent to x@m: stored. Ask id: 01ABC. The answer comes back…").as_deref(),
        Some("01ABC")
    );
    assert_eq!(ask_id("Ask id: 01-x_y"), Some("01-x_y".into()));
    assert_eq!(ask_id("no id here"), None);
    assert_eq!(ask_id("Ask id: ."), None);
}

#[test]
fn answers_become_replies() {
    assert_eq!(reply_of(Some(&json!({"reply": "once"}))), Reply::Once);
    assert_eq!(reply_of(Some(&json!({"reply": "session"}))), Reply::Session);
    assert!(matches!(
        reply_of(Some(&json!({"reply": "reject"}))),
        Reply::Reject(Some(_))
    ));
    // Dismissed, unknown, nothing: refused, never allowed.
    for a in [
        json!({"dismissed": true}),
        json!({"reply": "always"}),
        json!({}),
        json!(null),
    ] {
        assert!(matches!(reply_of(Some(&a)), Reply::Reject(_)), "{a}");
    }
    assert!(matches!(reply_of(None), Reply::Reject(_)));
    assert_eq!(
        answers_of(Some(&json!({"answers": [["a"], ["b", "c"]]})), 2),
        Some(vec![vec!["a".into()], vec!["b".into(), "c".into()]])
    );
    // The wrong count, a non-list, dismissed: no answers.
    assert_eq!(answers_of(Some(&json!({"answers": [["a"]]})), 2), None);
    assert_eq!(answers_of(Some(&json!({"answers": ["a"]})), 1), None);
    assert_eq!(answers_of(Some(&json!({"dismissed": true})), 1), None);
}

fn ask_msg(ask: serde_json::Value) -> Incoming {
    Incoming {
        id: "01ASK".into(),
        kind: Kind::Ask,
        from: "coordinator@m".into(),
        to: "me@m".into(),
        owner: None,
        body: String::new(),
        reply_to: Some("01REQ".into()),
        expects_reply: true,
        attachments: vec![],
        ask: Some(ask),
        answer: None,
    }
}

#[test]
fn a_received_permission_is_shown_saying_who_asks_and_saves_nothing() {
    let m = ask_msg(
        json!({"expires_at": 1, "permission": {"action": "shell", "command": "make deploy", "offer": ["once", "reject"]}}),
    );
    let Some(Received::Permission { request, offer }) = received(&m) else {
        panic!()
    };
    assert_eq!(request.action, "shell");
    assert_eq!(request.resources, vec!["make deploy"]);
    assert!(request.save.is_empty(), "never saved as a rule here");
    assert!(request.title.contains("coordinator@m") && request.title.contains("make deploy"));
    assert_eq!(offer, vec!["once", "reject"]);
}

#[test]
fn received_questions_become_a_carousel() {
    let m = ask_msg(json!({"expires_at": 1, "questions": [
        {"question": "Which DB?", "header": "DB", "options": [{"label": "pg", "description": "Postgres"}, {"label": "lite"}], "multiSelect": true},
        {"question": "Anything else?"},
        {"header": "no question"}
    ]}));
    let Some(Received::Questions(p)) = received(&m) else {
        panic!()
    };
    assert_eq!(p.len(), 2, "one without a question is skipped");
    assert_eq!(p[0].options[0].description, "Postgres");
    assert!(p[0].multiple && p[1].options.is_empty());
    assert_eq!(received(&ask_msg(json!({"expires_at": 1}))), None);
    let mut none = ask_msg(json!({}));
    none.ask = None;
    assert_eq!(received(&none), None);
}

#[test]
fn answers_stay_within_what_the_ask_offers() {
    let all: Vec<String> = ["once", "session", "reject"].map(String::from).to_vec();
    let no_session: Vec<String> = ["once", "reject"].map(String::from).to_vec();
    let only_reject: Vec<String> = vec!["reject".into()];
    assert_eq!(permission_answer("a", &Reply::Once, &all)["reply"], "once");
    assert_eq!(
        permission_answer("a", &Reply::Session, &all)["reply"],
        "session"
    );
    assert_eq!(
        permission_answer("a", &Reply::Always, &all)["reply"],
        "session",
        "always is for the session"
    );
    assert_eq!(
        permission_answer("a", &Reply::Always, &no_session)["reply"],
        "once"
    );
    assert_eq!(
        permission_answer("a", &Reply::Once, &only_reject)["reply"],
        "reject"
    );
    assert_eq!(
        permission_answer("a", &Reply::Reject(None), &all),
        json!({"reply_to": "a", "reply": "reject"})
    );
    assert_eq!(
        questions_answer("q", Some(vec![vec!["pg".into()]])),
        json!({"reply_to": "q", "answers": [["pg"]]})
    );
    assert_eq!(
        questions_answer("q", None),
        json!({"reply_to": "q", "dismissed": true})
    );
}
