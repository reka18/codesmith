//! A tool call's whole output, for `GET
//! /v1/sessions/{id}/tools/{call_id}/output` (D63, requirements L11–L14):
//! what the gateway reads from the session store. A call of the running
//! turn that isn't stored yet is answered by the process holding the
//! session ([`super::tap::Command::ToolOutput`]).

use crate::store::Store;
use codesmith_ai::Part;

/// The longest call id the route looks for.
pub const MAX_CALL_ID: usize = 256;
/// How far up a subagent's parents [`descends`] looks.
const MAX_DEPTH: usize = 16;

/// The text and error flag of call `call`'s result in `session`'s stored
/// history: the newest with that id. An undone turn's results aren't in
/// the history, so they aren't found.
pub fn stored(db: &Store, session: &str, call: &str) -> Option<(String, bool)> {
    let entries = db.entries_light(session).ok()?;
    crate::store::history_with_seqs(&entries)
        .iter()
        .rev()
        .filter(|(_, m)| !crate::runner::is_engine(m))
        .find_map(|(_, m)| {
            m.parts.iter().rev().find_map(|p| match p {
                Part::ToolResult {
                    id,
                    content,
                    is_error,
                    ..
                } if id == call => Some((content.clone(), *is_error)),
                _ => None,
            })
        })
}

/// Whether `child` is a subagent's session somewhere under `session`, by
/// the parents the store has. A session isn't its own child.
pub fn descends(db: &Store, child: &str, session: &str) -> bool {
    let mut at = child.to_string();
    for _ in 0..MAX_DEPTH {
        match db.get(&at).ok().flatten().and_then(|i| i.parent_id) {
            Some(p) if p == session => return true,
            Some(p) => at = p,
            None => return false,
        }
    }
    false
}

/// A path segment with its `%XX` escapes read, as a call id: `None` for a
/// bad escape, text that isn't UTF-8, a control character, nothing, or
/// more than [`MAX_CALL_ID`] bytes.
pub fn call_id(segment: &str) -> Option<String> {
    let b = segment.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    let s = String::from_utf8(out).ok()?;
    (!s.is_empty() && s.len() <= MAX_CALL_ID && !s.chars().any(char::is_control)).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Info, Record};
    use codesmith_ai::{Message, Role};

    fn session(db: &Store, id: &str, parent: Option<&str>) {
        db.create(&Info {
            id: id.into(),
            directory: "/p".into(),
            title: None,
            agent: "build".into(),
            model: "m/x".into(),
            parent_id: parent.map(str::to_string),
            created: 1,
            updated: 1,
            usage: Default::default(),
        })
        .unwrap();
    }

    fn result(db: &Store, session: &str, id: &str, content: &str, is_error: bool) -> i64 {
        let message = Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: id.into(),
                name: "shell".into(),
                content: content.into(),
                is_error,
                media: vec![],
            }],
        };
        db.append(session, &Record::Message { message }).unwrap()
    }

    #[test]
    fn the_newest_result_with_the_id_is_found_and_an_undone_one_is_not() {
        let db = Store::memory().unwrap();
        session(&db, "ses_a", None);
        assert_eq!(stored(&db, "ses_a", "c1"), None);
        assert_eq!(stored(&db, "nope", "c1"), None);
        result(&db, "ses_a", "c1", "first", false);
        result(&db, "ses_a", "c2", "other", true);
        assert_eq!(stored(&db, "ses_a", "c1"), Some(("first".into(), false)));
        assert_eq!(stored(&db, "ses_a", "c2"), Some(("other".into(), true)));
        let again = result(&db, "ses_a", "c1", "second", true);
        assert_eq!(stored(&db, "ses_a", "c1"), Some(("second".into(), true)));
        // Undo the second: the first is the newest again.
        db.append(
            "ses_a",
            &Record::Revert {
                from_seq: again,
                after: String::new(),
            },
        )
        .unwrap();
        assert_eq!(stored(&db, "ses_a", "c1"), Some(("first".into(), false)));
        // An id is matched whole, and a call isn't its result.
        assert_eq!(stored(&db, "ses_a", "c"), None);
        assert_eq!(stored(&db, "ses_a", ""), None);
        let call = Message {
            role: Role::Assistant,
            parts: vec![Part::ToolCall {
                id: "c5".into(),
                name: "read".into(),
                input: serde_json::json!({}),
                meta: None,
            }],
        };
        db.append("ses_a", &Record::Message { message: call })
            .unwrap();
        assert_eq!(stored(&db, "ses_a", "c5"), None);
    }

    #[test]
    fn a_child_is_under_its_parents_and_nothing_else() {
        let db = Store::memory().unwrap();
        session(&db, "ses_a", None);
        session(&db, "ses_b", None);
        session(&db, "sub", Some("ses_a"));
        session(&db, "deep", Some("sub"));
        session(&db, "theirs", Some("ses_b"));
        session(&db, "orphan", Some("gone"));
        assert!(descends(&db, "sub", "ses_a"));
        assert!(descends(&db, "deep", "ses_a"));
        assert!(descends(&db, "deep", "sub"));
        for (child, session) in [
            ("ses_a", "ses_a"),
            ("ses_a", "sub"),
            ("sub", "deep"),
            ("theirs", "ses_a"),
            ("ses_b", "ses_a"),
            ("orphan", "ses_a"),
            ("nope", "ses_a"),
            ("", "ses_a"),
            ("sub", ""),
        ] {
            assert!(!descends(&db, child, session), "{child} under {session}");
        }
        // A chain longer than it looks up, and a loop, end.
        let mut parent = "ses_a".to_string();
        for i in 0..MAX_DEPTH + 2 {
            let id = format!("d{i}");
            session(&db, &id, Some(&parent));
            parent = id;
        }
        assert!(descends(&db, &format!("d{}", MAX_DEPTH - 1), "ses_a"));
        assert!(!descends(&db, &format!("d{}", MAX_DEPTH + 1), "ses_a"));
        session(&db, "loop1", Some("loop2"));
        session(&db, "loop2", Some("loop1"));
        assert!(!descends(&db, "loop1", "ses_a"));
    }

    #[test]
    fn a_call_id_is_one_escaped_path_segment() {
        assert_eq!(call_id("toolu_01AbC-9").as_deref(), Some("toolu_01AbC-9"));
        assert_eq!(call_id("a%2Fb%20c%7C").as_deref(), Some("a/b c|"));
        assert_eq!(call_id("caf%C3%A9").as_deref(), Some("café"));
        assert_eq!(call_id("a+b").as_deref(), Some("a+b"), "a plus is a plus");
        assert_eq!(call_id("%25").as_deref(), Some("%"));
        for bad in [
            "", "%", "%2", "%zz", "%+1", "a%", "%ff", "%C3", "a%00b", "a%0Ab", "%7F",
        ] {
            assert_eq!(call_id(bad), None, "{bad}");
        }
        assert!(call_id(&"x".repeat(MAX_CALL_ID)).is_some());
        assert_eq!(call_id(&"x".repeat(MAX_CALL_ID + 1)), None);
        assert_eq!(call_id(&"%41".repeat(MAX_CALL_ID + 1)), None);
    }
}
