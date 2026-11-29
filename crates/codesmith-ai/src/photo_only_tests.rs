//! A user message of photos alone, with no text (D61), as each provider's
//! request carries it: the images, in order, and no text block at all,
//! neither a made-up one nor an empty one (which Anthropic, Bedrock and
//! Gemini refuse). None of these routes needs a text block beside an
//! image, so none is added.

use crate::{Media, Message, Part, Request, Role};
use serde_json::Value;

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
const JPEG: &str = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAEBAQ==";

fn photos() -> Message {
    Message {
        role: Role::User,
        parts: vec![
            Part::Media(Media::base64("image/png", PNG).named("a.png")),
            Part::Media(Media::base64("image/jpeg", JPEG).named("b.jpg")),
        ],
    }
}

/// A conversation with a photos-only prompt first, and one later after a
/// reply.
fn request() -> Request {
    Request {
        model: "test-model".into(),
        system: "sys".into(),
        messages: vec![
            photos(),
            Message {
                role: Role::Assistant,
                parts: vec![Part::text("Two images.")],
            },
            photos(),
        ],
        ..Default::default()
    }
}

/// Every string under a `text` key in `v`.
fn texts(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                if k == "text" {
                    if let Some(s) = x.as_str() {
                        out.push(s.to_string());
                    }
                }
                texts(x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| texts(x, out)),
        _ => {}
    }
}

/// The user turns' text: only the assistant's reply and the system prompt
/// may have any.
fn no_user_text(v: &Value, route: &str) {
    let mut t = Vec::new();
    texts(v, &mut t);
    for s in &t {
        assert!(
            s == "Two images." || s == "sys",
            "{route}: a text block that wasn't sent: {s:?} in {v}"
        );
    }
}

fn count(v: &Value, needle: &str) -> usize {
    v.to_string().matches(needle).count()
}

#[test]
fn anthropic_sends_the_images_alone() {
    let req = request();
    crate::anthropic::check(&req).unwrap();
    let b = crate::anthropic::body(&req);
    let m = b["messages"].as_array().unwrap();
    assert_eq!(m.len(), 3, "{b}");
    for i in [0, 2] {
        assert_eq!(m[i]["role"], "user");
        let types: Vec<&str> = m[i]["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["type"].as_str().unwrap())
            .collect();
        assert_eq!(types, ["image", "image"], "{b}");
    }
    no_user_text(&b["messages"], "anthropic");
    assert_eq!(count(&b, PNG), 2);
}

#[test]
fn openai_chat_sends_the_images_alone() {
    let req = request();
    crate::openai::check(&req).unwrap();
    let b = crate::openai::body(&req);
    let users: Vec<&Value> = b["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .collect();
    assert_eq!(users.len(), 2, "{b}");
    for u in users {
        let types: Vec<&str> = u["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["type"].as_str().unwrap())
            .collect();
        assert_eq!(types, ["image_url", "image_url"], "{b}");
    }
    no_user_text(&b["messages"], "openai chat");
    assert_eq!(count(&b, &format!("data:image/png;base64,{PNG}")), 2);
}

#[test]
fn openai_responses_sends_the_images_alone() {
    let req = request();
    crate::responses::check(&req).unwrap();
    let b = crate::responses::body(&req);
    let users: Vec<&Value> = b["input"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .collect();
    assert_eq!(users.len(), 2, "{b}");
    for u in users {
        let types: Vec<&str> = u["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["type"].as_str().unwrap())
            .collect();
        assert_eq!(types, ["input_image", "input_image"], "{b}");
    }
    no_user_text(&b["input"], "responses");
}

#[test]
fn gemini_sends_the_images_alone() {
    let req = request();
    crate::gemini::check(&req).unwrap();
    let b = crate::gemini::body(&req);
    let c = b["contents"].as_array().unwrap();
    assert_eq!(c.len(), 3, "{b}");
    for i in [0, 2] {
        assert_eq!(c[i]["role"], "user");
        let parts = c[i]["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 2, "{b}");
        assert!(parts.iter().all(|p| p.get("inlineData").is_some()), "{b}");
    }
    no_user_text(&b["contents"], "gemini");
}

#[test]
fn bedrock_sends_the_images_alone() {
    let req = request();
    crate::bedrock::check(&req).unwrap();
    let b = crate::bedrock::body(&req).unwrap();
    let m = b["messages"].as_array().unwrap();
    for i in [0, 2] {
        assert_eq!(m[i]["role"], "user");
        let content = m[i]["content"].as_array().unwrap();
        let images = content.iter().filter(|c| c.get("image").is_some()).count();
        assert_eq!(images, 2, "{b}");
        assert!(content.iter().all(|c| c.get("text").is_none()), "{b}");
    }
    no_user_text(&b["messages"], "bedrock");
}

#[test]
fn claude_code_gets_the_images_alone() {
    use crate::claude_agent::history;
    let prompt = history::from_messages(&[photos()]);
    let blocks = history::content(&prompt).unwrap();
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    assert!(blocks.iter().all(|b| b["type"] == "image"), "{blocks:?}");
    no_user_text(&Value::Array(blocks), "claude code");
}
