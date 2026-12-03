//! Questions over tailbus (D91): a headless session asks the agent whose
//! request it serves, and that agent's user answers in a question carousel.
//!
//! - **Asking** ([`Asks`], [`Asker`]): a permission that would ask, or the
//!   `question` tool, in a turn serving a tailbus request becomes an
//!   `ask_send` to the request's sender (tailbus's `RunAsk`). The turn
//!   waits for the answer (a message of kind `answer` with `reply_to` the
//!   ask's id) until the ask expires; no answer refuses, as an unattended
//!   run does. Outside such a turn nothing is asked.
//! - **Answering** ([`Received`]): a Telchar session that sent a request
//!   and gets an ask back shows it with its own permission prompt or
//!   question carousel, and sends the answer with `ask_answer`.
//!
//! [D91]: https://github.com/reka18/telchar-code/blob/main/DECISIONLOG.md#d91

use crate::permission::{Reply, Request};
use crate::question::{Choice, Prompt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long an ask stays open for its answer.
pub const ASK_FOR: Duration = Duration::from_secs(10 * 60);

/// What tailbus allows a question's header: 12 characters.
const HEADER_MAX: usize = 12;

/// What a refused ask tells the model.
pub const NO_ANSWER: &str = "Nobody answered this in time (it was asked of the agent that sent the request), so it's refused. Do without it, or say in your answer what you couldn't do.";

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The `ask` of an `ask_send` for permission request `req`: Allow once,
/// Allow for the rest of that session, or Reject.
pub fn permission_ask(req: &Request, expires_at: u64) -> Value {
    let resource = req.resources.join(", ");
    let mut p = json!({
        "action": req.action,
        "offer": ["once", "session", "reject"],
    });
    if req.action == "shell" {
        p["command"] = json!(resource);
    } else if !resource.is_empty() {
        p["resource"] = json!(resource);
    }
    if let Some(a) = req.access {
        p["access"] = json!(match a {
            crate::permission::Access::Read => "read",
            crate::permission::Access::Write => "write",
        });
    }
    json!({"expires_at": expires_at, "permission": p})
}

/// The `ask` of an `ask_send` for the `question` tool's `prompts`. A
/// header is cut to tailbus's 12 characters; options are sent only when
/// there are 2 to 4 of them (otherwise the question takes free text).
pub fn questions_ask(prompts: &[Prompt], expires_at: u64) -> Value {
    let qs: Vec<Value> = prompts
        .iter()
        .map(|p| {
            let header: String = p.header.chars().take(HEADER_MAX).collect();
            let mut q = json!({"question": p.question, "header": header});
            if (2..=4).contains(&p.options.len()) {
                q["options"] = p
                    .options
                    .iter()
                    .map(|o| {
                        let mut c = json!({"label": o.label});
                        if !o.description.is_empty() {
                            c["description"] = json!(o.description);
                        }
                        c
                    })
                    .collect();
            }
            if p.multiple {
                q["multiSelect"] = json!(true);
            }
            q
        })
        .collect();
    json!({"expires_at": expires_at, "questions": qs})
}

/// The ask id in an `ask_send` result's text (`… Ask id: <id>. …`).
pub fn ask_id(text: &str) -> Option<String> {
    let rest = text.split("Ask id: ").nth(1)?;
    let id: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    (!id.is_empty()).then_some(id)
}

/// A permission answer (`{"reply": …}`) as a [`Reply`]: anything else, or
/// none, refuses.
pub fn reply_of(answer: Option<&Value>) -> Reply {
    match answer.and_then(|a| a.get("reply")).and_then(Value::as_str) {
        Some("once") => Reply::Once,
        Some("session") => Reply::Session,
        Some("reject") => Reply::Reject(Some(
            "The user of the agent that sent this request rejected it.".into(),
        )),
        _ => Reply::Reject(Some(NO_ANSWER.into())),
    }
}

/// A questions answer (`{"answers": [[…], …]}`): `None` when dismissed,
/// missing, or not one list per question.
pub fn answers_of(answer: Option<&Value>, count: usize) -> Option<Vec<Vec<String>>> {
    let a = answer?.get("answers")?.as_array()?;
    let out: Vec<Vec<String>> = a
        .iter()
        .map(|q| {
            q.as_array().map(|l| {
                l.iter()
                    .filter_map(|s| s.as_str().map(str::to_string))
                    .collect()
            })
        })
        .collect::<Option<_>>()?;
    (out.len() == count).then_some(out)
}

/// Asks in flight, and the request the running turn serves.
pub struct Asks {
    mcp: Arc<crate::mcp::Mcp>,
    server: String,
    handle: tokio::runtime::Handle,
    /// The tailbus request the running turn serves, if one started it.
    serving: Mutex<Option<String>>,
    /// Answers by ask id: a waiting ask's sender, or an answer that came
    /// before its ask was registered.
    waiting: Mutex<HashMap<String, Slot>>,
    /// Set by [`Asks::abandon`] until the next [`Asks::serve`]: an ask
    /// started after it (or registering as it came) ends at once.
    abandoned: std::sync::atomic::AtomicBool,
    ask_for: Duration,
}

enum Slot {
    Waiting(std::sync::mpsc::Sender<Value>),
    Early(Value),
}

impl Asks {
    /// Asks through MCP server `server`, from inside the runtime `handle`
    /// runs.
    pub fn new(
        mcp: Arc<crate::mcp::Mcp>,
        server: String,
        handle: tokio::runtime::Handle,
    ) -> Arc<Asks> {
        Arc::new(Asks {
            mcp,
            server,
            handle,
            serving: Mutex::new(None),
            waiting: Mutex::new(HashMap::new()),
            abandoned: std::sync::atomic::AtomicBool::new(false),
            ask_for: ASK_FOR,
        })
    }

    /// The same, waiting `ask_for` for each answer (tests use a short one).
    pub fn with_wait(self: Arc<Self>, ask_for: Duration) -> Arc<Asks> {
        let mut a = Arc::try_unwrap(self).unwrap_or_else(|_| panic!("Asks shared already"));
        a.ask_for = ask_for;
        Arc::new(a)
    }

    /// Set the tailbus request the running turn serves (`None` after it).
    pub fn serve(&self, request: Option<String>) {
        *self.serving.lock().unwrap() = request;
        self.abandoned
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    /// End every ask waiting for an answer, unanswered, so a turn blocked
    /// on one can stop: the request it serves was cancelled, or the agent
    /// is shutting down. The ask refuses.
    pub fn abandon(&self) {
        // Marked first: an ask that registers after the drain below sees
        // it (a cancel can arrive between `ask_send` and the wait).
        self.abandoned
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut w = self.waiting.lock().unwrap();
        w.retain(|_, slot| match slot {
            Slot::Waiting(tx) => {
                let _ = tx.send(Value::Null);
                false
            }
            Slot::Early(_) => true,
        });
    }

    /// The request the running turn serves, if any.
    pub fn serving(&self) -> Option<String> {
        self.serving.lock().unwrap().clone()
    }

    /// Take `m` if it answers an ask: `true` when it did.
    pub fn deliver(&self, m: &crate::tailbus_peer::Incoming) -> bool {
        if m.kind != crate::tailbus_peer::Kind::Answer {
            return false;
        }
        let Some(id) = m.reply_to.clone() else {
            return false;
        };
        let answer = m.answer.clone().unwrap_or(Value::Null);
        let mut w = self.waiting.lock().unwrap();
        match w.remove(&id) {
            Some(Slot::Waiting(tx)) => {
                let _ = tx.send(answer);
            }
            _ => {
                w.insert(id, Slot::Early(answer));
            }
        }
        true
    }

    /// Ask `ask` of the sender of the request being served and wait for its
    /// answer. `None`: nothing is being served, the ask was refused, or no
    /// answer came in time. Blocks: call it where blocking is allowed (an
    /// asker, under `block_in_place`).
    fn ask(&self, make: impl FnOnce(u64) -> Value) -> Option<Value> {
        let request = self.serving.lock().unwrap().clone()?;
        if self.abandoned.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        let client = self.mcp.client(&self.server)?;
        let expires_at = now_ms() + self.ask_for.as_millis() as u64;
        let args = json!({"reply_to": request, "ask": make(expires_at)});
        let r = self
            .handle
            .block_on(client.call_raw("ask_send", args))
            .ok()?;
        let (text, is_error) = crate::mcp::result_text(&r);
        if is_error {
            return None;
        }
        let id = ask_id(&text)?;
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let mut w = self.waiting.lock().unwrap();
            if let Some(Slot::Early(a)) = w.remove(&id) {
                return Some(a);
            }
            // Abandoned while the ask went out: don't wait for it.
            if self.abandoned.load(std::sync::atomic::Ordering::SeqCst) {
                return None;
            }
            w.insert(id.clone(), Slot::Waiting(tx));
        }
        let got = rx.recv_timeout(self.ask_for).ok();
        self.waiting.lock().unwrap().remove(&id);
        got
    }
}

/// A headless session's asker and questioner: asks go to the sender of
/// the tailbus request the turn serves ([`Asks`]); with none, or no
/// answer, a permission is refused and questions are dismissed.
pub struct Asker(pub Arc<Asks>);

impl crate::permission::Asker for Asker {
    fn ask(&self, req: &Request) -> Reply {
        match self.0.ask(|at| permission_ask(req, at)) {
            Some(a) => reply_of(Some(&a)),
            None => Reply::Reject(Some(
                "This is a headless agent: nobody here can approve this request, and the agent that sent it didn't answer, so it's refused. Do without it, or say in your answer what you couldn't do.".into(),
            )),
        }
    }
}

impl crate::question::Questioner for Asker {
    fn ask(&self, prompts: &[Prompt]) -> Option<Vec<Vec<String>>> {
        let a = self.0.ask(|at| questions_ask(prompts, at))?;
        answers_of(Some(&a), prompts.len())
    }
}

/// An ask received from an agent serving this session's request, as this
/// session's user is shown it.
#[derive(Debug, Clone, PartialEq)]
pub enum Received {
    /// A permission: shown as a permission prompt; `offer` is what it may
    /// be answered with (`once`, `session`, `reject`).
    Permission {
        request: Request,
        offer: Vec<String>,
    },
    /// Questions: shown as a carousel.
    Questions(Vec<Prompt>),
}

/// What ask `m` asks, or `None` when it carries neither a permission nor
/// questions.
pub fn received(m: &crate::tailbus_peer::Incoming) -> Option<Received> {
    let ask = m.ask.as_ref()?;
    if let Some(p) = ask.get("permission").filter(|p| p.is_object()) {
        let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let action = s("action");
        let resource = if p.get("command").is_some() {
            s("command")
        } else {
            s("resource")
        };
        let offer: Vec<String> = p
            .get("offer")
            .and_then(Value::as_array)
            .map(|o| {
                o.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_else(|| vec!["once".into(), "reject".into()]);
        let access = match s("access").as_str() {
            "read" => Some(crate::permission::Access::Read),
            "write" => Some(crate::permission::Access::Write),
            _ => None,
        };
        let title = if resource.is_empty() {
            format!("{} (asked by {}, working on your request)", action, m.from)
        } else {
            format!(
                "{action}: {resource} (asked by {}, working on your request)",
                m.from
            )
        };
        return Some(Received::Permission {
            request: Request {
                action,
                resources: if resource.is_empty() {
                    vec![]
                } else {
                    vec![resource]
                },
                // Nothing is saved here: the answer is for the asking agent.
                save: vec![],
                title,
                access,
            },
            offer,
        });
    }
    let qs = ask.get("questions")?.as_array()?;
    let prompts: Vec<Prompt> = qs
        .iter()
        .filter_map(|q| {
            Some(Prompt {
                question: q.get("question")?.as_str()?.to_string(),
                header: q
                    .get("header")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                options: q
                    .get("options")
                    .and_then(Value::as_array)
                    .map(|o| {
                        o.iter()
                            .filter_map(|c| {
                                Some(Choice {
                                    label: c.get("label")?.as_str()?.to_string(),
                                    description: c
                                        .get("description")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string(),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                multiple: q
                    .get("multiSelect")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect();
    (!prompts.is_empty()).then_some(Received::Questions(prompts))
}

/// The `ask_answer` arguments for a permission prompt's `reply` to ask
/// `id`, within what the ask `offer`s: "always" counts as for the session
/// (the answer is for the asking agent's session, never saved), and a
/// reply it doesn't offer falls back to once, then reject.
pub fn permission_answer(id: &str, reply: &Reply, offer: &[String]) -> Value {
    let has = |r: &str| offer.iter().any(|o| o == r);
    let r = match reply {
        Reply::Always | Reply::Session if has("session") => "session",
        Reply::Once | Reply::Always | Reply::Session if has("once") => "once",
        _ => "reject",
    };
    json!({"reply_to": id, "reply": r})
}

/// The `ask_answer` arguments for a carousel's `answers` to ask `id`:
/// dismissed when there are none.
pub fn questions_answer(id: &str, answers: Option<Vec<Vec<String>>>) -> Value {
    match answers {
        Some(a) => json!({"reply_to": id, "answers": a}),
        None => json!({"reply_to": id, "dismissed": true}),
    }
}

#[cfg(test)]
#[path = "tailbus_asks_tests.rs"]
mod tests;
