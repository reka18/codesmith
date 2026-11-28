//! The prompt as the user typed it is kept with its stored message when
//! what the turn sent differs (a skill, a command's template or a
//! mentioned file joined in), for the phones' transcripts (remote access,
//! S25). See `codesmith_core::store::Record::Typed`.

mod support;

use codesmith_core::store::Record;
use serde_json::json;
use support::H;

/// The typed records of the session, as (the message's seq, its text).
fn typed(h: &H) -> Vec<(i64, String)> {
    h.store()
        .entries(&h.s.id)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.record {
            Record::Typed { seq, text } => Some((seq, text)),
            _ => None,
        })
        .collect()
}

/// The seq of the latest user message.
fn last_user(h: &H) -> i64 {
    h.store()
        .entries(&h.s.id)
        .unwrap()
        .into_iter()
        .rev()
        .find(|e| {
            matches!(&e.record, Record::Message { message } if message.role == codesmith_ai::Role::User)
        })
        .unwrap()
        .seq
}

async fn with_skill() -> H {
    let mut h = H::with(json!({}), None).await;
    let dir = h.root().join(".codesmith/skills/effect");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: effect\ndescription: The effect skill\n---\nUse Effect\n",
    )
    .unwrap();
    h.renew();
    h
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_sent_as_typed_keeps_nothing_more() {
    let mut h = H::new().await;
    h.s.set_typed("list files");
    h.prompt("list files").await;
    assert_eq!(typed(&h), []);
    // Nor does a prompt whose owner says nothing.
    h.prompt("and again").await;
    assert_eq!(typed(&h), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_with_a_mentioned_file_keeps_what_was_typed() {
    let mut h = H::new().await;
    h.s.set_typed("look at @a.rs");
    h.prompt("look at @a.rs\n\nCalled the Read tool with the following input: {}\nfn a() {}")
        .await;
    assert_eq!(typed(&h), [(last_user(&h), "look at @a.rs".to_string())]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_mentioning_a_skill_needs_nothing_more() {
    let mut h = with_skill().await;
    h.s.set_typed("Use @effect here");
    h.prompt("Use @effect here").await;
    // The stored message has the skill's content before the text, and its
    // stored text leaves that out, as views do.
    let m = h.store().history(&h.s.id).unwrap()[0].clone();
    assert_eq!(m.parts.len(), 2, "{m:?}");
    assert_eq!(codesmith_core::store::stored_text(&m), "Use @effect here");
    assert_eq!(typed(&h), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_keeps_the_line_typed() {
    let mut h = H::new().await;
    let c = codesmith_core::command::Command {
        template: "Review $ARGUMENTS carefully.".into(),
        ..Default::default()
    };
    h.s.run_command(
        "/check the parser",
        &c,
        "the parser",
        vec![],
        &mut support::Quiet,
    )
    .await
    .unwrap();
    assert_eq!(
        typed(&h),
        [(last_user(&h), "/check the parser".to_string())]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_typed_goes_only_with_the_next_turn() {
    let mut h = H::with(
        json!({"permissions": [{"action": "skill", "resource": "*", "effect": "deny"}]}),
        None,
    )
    .await;
    let dir = h.root().join(".codesmith/skills/effect");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: effect\ndescription: The effect skill\n---\nUse Effect\n",
    )
    .unwrap();
    h.renew();
    // Refused before anything is stored: its typed text is gone too.
    h.s.set_typed("typed for @effect");
    assert!(h.s.prompt("@effect", &mut support::Quiet).await.is_err());
    h.prompt("the next one").await;
    assert_eq!(typed(&h), []);
}

// A fork copies what was typed with the messages it copies.
#[tokio::test(flavor = "multi_thread")]
async fn a_fork_keeps_what_was_typed() {
    let mut h = H::new().await;
    h.s.set_typed("look at @a.rs");
    h.prompt("look at @a.rs, expanded").await;
    let seq = last_user(&h);
    let entries = h.store().entries(&h.s.id).unwrap();
    let copied =
        codesmith_core::fork::copied(&entries, codesmith_core::fork::Boundary::Through(seq));
    assert!(copied
        .iter()
        .any(|e| matches!(&e.record, Record::Typed { seq: s, text } if *s == seq && text == "look at @a.rs")));
}
