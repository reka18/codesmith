//! A running turn's messages, rebuilt from its events in serve's message
//! format (S20's `turn.partial`). Only the session's own events count: a
//! subagent's (those with `child`) belong to its own session.

use codesmith_ai::{Message, Part, Reasoning, Role};
use serde_json::Value;

/// A message as a snapshot gives it: serve's record format, and for a
/// user's message with text or media also `text`, the prompt as typed
/// (`typed`, when it was kept), else its stored text: `""` for photos sent
/// without any. Tool results have none.
pub fn message_json(m: &Message, typed: Option<&str>) -> Value {
    let mut v = serde_json::to_value(m).unwrap_or_default();
    // A rebuilt turn's photos-only prompt has no parts at all.
    let has_text = m.parts.is_empty()
        || m.parts
            .iter()
            .any(|p| matches!(p, Part::Text(_) | Part::Media(_)));
    if m.role == Role::User && (typed.is_some() || has_text) {
        v["text"] = typed
            .map_or_else(|| crate::store::stored_text(m), str::to_string)
            .into();
    }
    v
}

/// [`message_json`] for each of `messages`, none with a kept prompt.
pub fn messages_json(messages: &[Message]) -> Value {
    messages.iter().map(|m| message_json(m, None)).collect()
}

#[derive(Debug, Default, Clone)]
pub struct Rebuild {
    messages: Vec<Message>,
}

impl Rebuild {
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// The assistant message the next part goes in.
    fn assistant(&mut self) -> &mut Message {
        if self
            .messages
            .last()
            .is_none_or(|m| m.role != Role::Assistant)
        {
            self.messages.push(Message {
                role: Role::Assistant,
                parts: vec![],
            });
        }
        self.messages.last_mut().unwrap()
    }

    pub fn apply(&mut self, ev: &Value) {
        if ev.get("child").is_some_and(|c| !c.is_null()) {
            return;
        }
        let s = |k: &str| ev[k].as_str().unwrap_or("").to_string();
        match ev["type"].as_str().unwrap_or("") {
            // Photos sent without text: a message with no parts, never
            // an empty text one.
            "user_message" => self.messages.push(match s("text") {
                t if t.is_empty() => Message {
                    role: Role::User,
                    parts: vec![],
                },
                t => Message::user(t),
            }),
            "text" => {
                let m = self.assistant();
                match m.parts.last_mut() {
                    Some(Part::Text(t)) => t.text.push_str(&s("delta")),
                    _ => m.parts.push(Part::text(s("delta"))),
                }
            }
            "reasoning" => {
                let m = self.assistant();
                match m.parts.last_mut() {
                    Some(Part::Reasoning(r)) => r.text.push_str(&s("delta")),
                    _ => m.parts.push(Part::Reasoning(Reasoning {
                        text: s("delta"),
                        meta: None,
                    })),
                }
            }
            "tool_start" => {
                let part = Part::ToolCall {
                    id: s("id"),
                    name: s("name"),
                    input: ev["input"].clone(),
                    meta: None,
                };
                self.assistant().parts.push(part);
            }
            "tool_end" => {
                let part = Part::ToolResult {
                    id: s("id"),
                    name: s("name"),
                    content: s("output"),
                    is_error: ev["error"].as_bool().unwrap_or(false),
                    media: vec![],
                };
                // Results of one step share a user message, as stored.
                match self.messages.last_mut() {
                    Some(m)
                        if m.role == Role::User
                            && !m.parts.is_empty()
                            && m.parts.iter().all(|p| matches!(p, Part::ToolResult { .. })) =>
                    {
                        m.parts.push(part)
                    }
                    _ => self.messages.push(Message {
                        role: Role::User,
                        parts: vec![part],
                    }),
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Photos sent without text rebuild as a prompt with no parts, shown
    // with an empty `text`: never an invented or empty text part, and a
    // tool's result never joins it.
    #[test]
    fn a_photos_only_prompt_has_no_text_part() {
        let mut r = Rebuild::default();
        for ev in [
            json!({"type": "turn_start"}),
            json!({"type": "user_message", "text": "", "attachments": [{"id": "att_x"}]}),
            json!({"type": "tool_end", "id": "c1", "name": "shell", "output": "a", "error": false}),
        ] {
            r.apply(&ev);
        }
        let v = messages_json(r.messages());
        assert_eq!(v[0]["parts"], json!([]));
        assert_eq!(v[0]["text"], "");
        assert_eq!(v[1]["parts"][0]["type"], "tool_result");
        assert!(v[1].get("text").is_none(), "tool results have no text");
        // A stored photo-only message: its media, and an empty text.
        let m = Message {
            role: Role::User,
            parts: vec![Part::Media(codesmith_ai::Media::base64(
                "image/png",
                "AA==",
            ))],
        };
        let v = message_json(&m, None);
        assert_eq!(v["text"], "");
        assert_eq!(v["parts"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_turn_in_serves_message_format() {
        let mut r = Rebuild::default();
        for ev in [
            json!({"type": "turn_start"}),
            json!({"type": "user_message", "text": "list files"}),
            json!({"type": "text", "delta": "Look"}),
            json!({"type": "text", "delta": "ing."}),
            json!({"type": "tool_start", "id": "c1", "name": "shell", "input": {"command": "ls"}}),
            json!({"type": "tool_start", "id": "c9", "name": "read", "input": {}, "child": "ses_sub"}),
            json!({"type": "tool_end", "id": "c1", "name": "shell", "output": "a\n", "error": false}),
            json!({"type": "text", "delta": "Done."}),
        ] {
            r.apply(&ev);
        }
        let v = serde_json::to_value(r.messages()).unwrap();
        assert_eq!(v[0]["role"], "user");
        assert_eq!(
            v[1]["parts"][0],
            json!({"type": "text", "data": "Looking."})
        );
        assert_eq!(v[1]["parts"][1]["data"]["id"], "c1");
        assert_eq!(
            v[1]["parts"].as_array().unwrap().len(),
            2,
            "not the subagent's"
        );
        assert_eq!(v[2]["parts"][0]["data"]["content"], "a\n");
        assert_eq!(v[3]["parts"][0]["data"], "Done.");
    }
}
