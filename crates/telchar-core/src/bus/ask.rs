//! A headless agent's asks over the local bus (D101): a permission request
//! or a question goes to the session whose request the agent is serving,
//! whose user answers it with their usual permission prompt or question
//! carousel (on a phone too, for a background session).
//!
//! - The agent sends an `ask` ([`Kind::Ask`]) with `reply_to` the request.
//!   The broker sends it to the request's sender, and refuses one about a
//!   request this member wasn't sent or already answered.
//! - The sender answers once with an `answer` ([`Kind::Answer`],
//!   `reply_to` the ask). The agent may instead withdraw the ask, with an
//!   `answer` of its own carrying `withdrawn`, when it stops waiting.
//! - The agent waits until the answer comes, the sender cancels (a
//!   question dismissed), the sender leaves the bus, the agent shuts down,
//!   or [`ask_timeout`] passes. Anything but an answer refuses, and the
//!   model is told why.
//!
//! Bodies are JSON: [`AskBody`] and [`AnswerBody`].

use super::{Bus, Kind, Message, SessionKind};
use crate::permission::{Access, Asker, Reply, Request};
use crate::question::{Answers, Prompt, Questioner};
use crate::race::{Answerer, Race};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often a waiting ask checks that the sender is still on the bus.
const POLL: Duration = Duration::from_secs(1);
/// Checks in a row the sender must be missing from to count as gone (a
/// reconnect takes a moment).
const GONE_AFTER: u32 = 2;

/// What an ask asks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AskBody {
    /// A permission request, as the agent's gate would show it.
    Permission {
        action: String,
        #[serde(default)]
        resources: Vec<String>,
        title: String,
        /// `read` or `write`, for a request about paths outside the
        /// agent's project.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        access: Option<String>,
    },
    /// Questions, as the `question` tool asks them.
    Question { prompts: Vec<Prompt> },
}

impl AskBody {
    pub fn permission(req: &Request) -> AskBody {
        AskBody::Permission {
            action: req.action.clone(),
            resources: req.resources.clone(),
            title: req.title.clone(),
            access: req.access.map(|a| a.as_str().to_string()),
        }
    }
}

/// An answer to an ask: one of its fields is set.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnswerBody {
    /// A permission's: `once`, `session` or `reject`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    /// What the user said with a `reject`, for the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// A question's: one list of answers per prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Vec<Vec<String>>>,
    /// The sender's user cancelled it (dismissed the questions), or the
    /// sender couldn't show it: why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<String>,
    /// From the agent: it stopped waiting, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawn: Option<String>,
}

impl AnswerBody {
    /// The answer for a permission prompt's `reply`. "Always" is for the
    /// session: an answer from another session is never saved as a rule.
    pub fn of_reply(reply: &Reply) -> AnswerBody {
        match reply {
            Reply::Once => AnswerBody {
                reply: Some("once".into()),
                ..Default::default()
            },
            Reply::Always | Reply::Session => AnswerBody {
                reply: Some("session".into()),
                ..Default::default()
            },
            Reply::Reject(m) => AnswerBody {
                reply: Some("reject".into()),
                message: m.clone().filter(|m| !m.trim().is_empty()),
                ..Default::default()
            },
        }
    }

    pub fn cancelled(why: &str) -> AnswerBody {
        AnswerBody {
            cancelled: Some(why.to_string()),
            ..Default::default()
        }
    }

    /// What the agent's gate gets for this answer from `name`.
    pub fn to_reply(&self, name: &str) -> Reply {
        if let Some(why) = &self.cancelled {
            return Reply::Reject(Some(format!(
                "{name} cancelled this request for permission ({why}), so it's refused. {CARRY_ON}"
            )));
        }
        match self.reply.as_deref() {
            Some("once") => Reply::Once,
            Some("session") | Some("always") => Reply::Session,
            Some("reject") => Reply::Reject(Some(match &self.message {
                Some(m) => format!("{name}'s user declined this: {m}"),
                None => format!("{name}'s user declined this. {CARRY_ON}"),
            })),
            _ => Reply::Reject(Some(format!(
                "{name} sent an answer Telchar couldn't read, so it's refused. {CARRY_ON}"
            ))),
        }
    }
}

const CARRY_ON: &str = "Carry on without it, or say in your answer what couldn't be done and why.";

/// How long an ask waits for its answer: `remote.prompt_timeout` in the
/// agent's global config (30 minutes unless set; `None`, for ever, with
/// `0`), as a prompt a phone may answer waits.
pub fn ask_timeout() -> Option<Duration> {
    crate::remote::settings::load_from(&crate::paths::config_dir())
        .map(|s| s.prompt_timeout)
        .unwrap_or(Some(crate::remote::settings::PROMPT_TIMEOUT))
}

/// The request a turn serves: whom its asks go to.
#[derive(Debug, Clone)]
struct Turn {
    request: String,
    session: String,
    name: String,
}

/// The agent's side: its gate's [`Asker`] and its [`Questioner`], asking
/// the sender of the request being served. Needs a Tokio runtime.
pub struct Asks {
    bus: Mutex<Option<Bus>>,
    turn: Mutex<Option<Turn>>,
    timeout: Option<Duration>,
    stop: Mutex<Option<tokio::sync::watch::Receiver<bool>>>,
    handle: tokio::runtime::Handle,
    /// What an ask gets in a turn no request started.
    nobody: String,
}

impl Asks {
    /// Asks that wait up to `timeout` (`None`: until answered, cancelled
    /// or the sender leaves). `nobody` is what one gets in a turn no
    /// request started. Call inside a Tokio runtime.
    pub fn new(timeout: Option<Duration>, nobody: &str) -> Arc<Asks> {
        Arc::new(Asks {
            bus: Mutex::new(None),
            turn: Mutex::new(None),
            timeout,
            stop: Mutex::new(None),
            handle: tokio::runtime::Handle::current(),
            nobody: nobody.to_string(),
        })
    }

    pub fn set_bus(&self, b: Bus) {
        *self.bus.lock().unwrap() = Some(b);
    }

    /// Stop waiting (withdrawing the ask) once `rx` turns true: the agent
    /// is shutting down.
    pub fn set_stop(&self, rx: tokio::sync::watch::Receiver<bool>) {
        *self.stop.lock().unwrap() = Some(rx);
    }

    /// The turn that follows serves `m`: asks go to its sender when it's a
    /// request from a foreground session, and are refused otherwise.
    pub fn begin(&self, m: &Message) {
        let foreground = matches!(
            m.from_kind,
            Some(SessionKind::Interactive | SessionKind::Background)
        );
        *self.turn.lock().unwrap() = (m.kind == Kind::Request && foreground).then(|| Turn {
            request: m.id.clone(),
            session: m.from.clone(),
            name: m.from_name.clone(),
        });
    }

    /// The turn ended.
    pub fn end(&self) {
        *self.turn.lock().unwrap() = None;
    }

    /// Ask the sender, and wait for its answer; why not, when there's
    /// none. Called on a blocking section of the session task.
    fn exchange(&self, body: AskBody) -> Result<(AnswerBody, String), String> {
        let turn = self.turn.lock().unwrap().clone();
        let bus = self.bus.lock().unwrap().clone();
        let (Some(turn), Some(bus)) = (turn, bus) else {
            return Err(self.nobody.clone());
        };
        let stop = self.stop.lock().unwrap().clone();
        let timeout = self.timeout;
        let (tx, rx) = std::sync::mpsc::channel();
        let name = turn.name.clone();
        self.handle.spawn(async move {
            let _ = tx.send(converse(&bus, &turn, &body, timeout, stop).await);
        });
        rx.recv()
            .unwrap_or_else(|_| Err(format!("Asking {name} stopped. {CARRY_ON}")))
            .map(|a| (a, name))
    }
}

/// Send the ask and wait for its answer.
async fn converse(
    bus: &Bus,
    turn: &Turn,
    body: &AskBody,
    timeout: Option<Duration>,
    mut stop: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<AnswerBody, String> {
    let name = &turn.name;
    let text = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let sent = bus
        .send("", Kind::Ask, &text, Some(&turn.request), 0)
        .await
        .map_err(|e| format!("Couldn't ask {name}: {e}. {CARRY_ON}"))?;
    let Some(id) = sent
        .first()
        .and_then(|v| v["id"].as_str())
        .map(str::to_string)
    else {
        return Err(format!(
            "Couldn't ask {name}: the bus took no ask. {CARRY_ON}"
        ));
    };
    let deadline = timeout.map(|t| Instant::now() + t);
    let mut missing = 0;
    loop {
        let step = match deadline {
            Some(d) => d.saturating_duration_since(Instant::now()).min(POLL),
            None => POLL,
        };
        if step.is_zero() {
            let t = crate::remote::tap::human_duration(timeout.unwrap_or_default());
            withdraw(bus, &id, &format!("nobody answered within {t}")).await;
            return Err(format!(
                "Nobody in {name} answered within {t}, so it's refused. {CARRY_ON}"
            ));
        }
        let stopping = async {
            match stop.as_mut() {
                Some(rx) => {
                    let _ = rx.wait_for(|s| *s).await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            m = bus.wait(step, Some(&id)) => {
                if let Some(m) = m {
                    return serde_json::from_str::<AnswerBody>(&m.body).map_err(|_| {
                        format!("{name} sent an answer Telchar couldn't read, so it's refused. {CARRY_ON}")
                    });
                }
            }
            _ = stopping => {
                withdraw(bus, &id, "the agent is shutting down").await;
                return Err(format!(
                    "The agent is shutting down, so this is refused before {name} answered."
                ));
            }
        }
        match bus.peers().await {
            Ok(peers) if !peers.iter().any(|p| p.session == turn.session) => {
                missing += 1;
                if missing >= GONE_AFTER {
                    withdraw(bus, &id, "the session that sent the request left the bus").await;
                    return Err(format!(
                        "{name}, which sent the request, left the bus before answering, so it's refused. {CARRY_ON}"
                    ));
                }
            }
            Ok(_) => missing = 0,
            Err(_) => {}
        }
    }
}

/// Tell the session asked that ask `id` is no longer waited on.
async fn withdraw(bus: &Bus, id: &str, why: &str) {
    let body = AnswerBody {
        withdrawn: Some(why.to_string()),
        ..Default::default()
    };
    let text = serde_json::to_string(&body).unwrap_or_default();
    let _ = bus.send("", Kind::Answer, &text, Some(id), 0).await;
}

impl Asker for Asks {
    fn ask(&self, req: &Request) -> Reply {
        match self.exchange(AskBody::permission(req)) {
            Ok((a, name)) => a.to_reply(&name),
            Err(why) => Reply::Reject(Some(why)),
        }
    }
}

impl Questioner for Asks {
    fn ask(&self, prompts: &[Prompt]) -> Option<Vec<Vec<String>>> {
        match self.exchange(AskBody::Question {
            prompts: prompts.to_vec(),
        }) {
            Ok((a, _)) => a.answers,
            Err(_) => None,
        }
    }
}

/// Answer ask `m` with "cancelled", for a session that can't show it.
pub async fn decline(bus: &Bus, m: &Message, why: &str) {
    let text = serde_json::to_string(&AnswerBody::cancelled(why)).unwrap_or_default();
    let _ = bus.send("", Kind::Answer, &text, Some(&m.id), 0).await;
    let _ = bus.ack(&m.id).await;
}

/// A prompt open for an ask, closed when it's withdrawn.
enum Open {
    Permission(Race<Reply>),
    Question(Race<Answers>),
}

/// The asked session's side: shows asks it gets with its own asker and
/// questioner (and so on a phone with control of it), and sends the
/// answers back.
#[derive(Default)]
pub struct Asked {
    open: Mutex<HashMap<String, Open>>,
}

/// What ask `m` asks, as the asked session's user is shown it: the
/// request, titled with who asks, or the questions with who asks in the
/// first one's header.
pub fn shown(m: &Message) -> Option<AskBody> {
    let body: AskBody = serde_json::from_str(&m.body).ok()?;
    Some(match body {
        AskBody::Permission {
            action,
            resources,
            title,
            access,
        } => AskBody::Permission {
            title: format!(
                "{} (asked by {}, working on your request)",
                if title.is_empty() { &action } else { &title },
                m.from_name
            ),
            action,
            resources,
            access,
        },
        AskBody::Question { mut prompts } => {
            if prompts.is_empty() {
                return None;
            }
            for p in prompts.iter_mut() {
                p.question = format!("{} (asked by {})", p.question, m.from_name);
            }
            AskBody::Question { prompts }
        }
    })
}

/// Who an ask from `m` is shown as asking: its sender, said to be a
/// headless agent when it is.
pub fn asker_name(m: &Message) -> String {
    match m.from_kind {
        Some(SessionKind::Headless) => format!("{} (headless agent)", m.from_name),
        _ => m.from_name.clone(),
    }
}

impl Asked {
    pub fn new() -> Arc<Asked> {
        Arc::new(Asked::default())
    }

    /// Show ask `m` with `asker` (or `questioner`) on a thread of its own,
    /// and send the answer back over `bus`. Call inside a Tokio runtime.
    pub fn show(
        self: &Arc<Self>,
        bus: Bus,
        m: Message,
        asker: Arc<dyn Asker>,
        questioner: Option<Arc<dyn Questioner>>,
    ) {
        let handle = tokio::runtime::Handle::current();
        let Some(body) = shown(&m) else {
            handle.spawn(async move {
                decline(&bus, &m, "this Telchar couldn't read the ask").await;
            });
            return;
        };
        let me = self.clone();
        std::thread::spawn(move || {
            let by = asker_name(&m);
            let answer = match body {
                AskBody::Permission {
                    action,
                    resources,
                    title,
                    access,
                } => {
                    let req = Request {
                        action,
                        resources,
                        // Nothing is saved here: the answer is the agent's.
                        save: vec![],
                        title,
                        access: match access.as_deref() {
                            Some("read") => Some(Access::Read),
                            Some("write") => Some(Access::Write),
                            _ => None,
                        },
                    };
                    let race: Race<Reply> = Race::new(false);
                    me.open
                        .lock()
                        .unwrap()
                        .insert(m.id.clone(), Open::Permission(race.clone()));
                    asker
                        .ask_racing(&req, Some(&by), &race)
                        .map(|r| AnswerBody::of_reply(&r))
                }
                AskBody::Question { prompts } => match questioner {
                    None => Some(AnswerBody::cancelled("nobody here can answer questions")),
                    Some(q) => {
                        let race: Race<Answers> = Race::new(false);
                        me.open
                            .lock()
                            .unwrap()
                            .insert(m.id.clone(), Open::Question(race.clone()));
                        q.ask_racing(&prompts, &race).map(|a| match a {
                            Some(a) => AnswerBody {
                                answers: Some(a),
                                ..Default::default()
                            },
                            None => AnswerBody::cancelled("the questions were dismissed"),
                        })
                    }
                },
            };
            me.open.lock().unwrap().remove(&m.id);
            handle.block_on(async {
                // None: withdrawn while it was shown, so nothing to send.
                if let Some(a) = answer {
                    let text = serde_json::to_string(&a).unwrap_or_default();
                    let _ = bus.send("", Kind::Answer, &text, Some(&m.id), 0).await;
                }
                let _ = bus.ack(&m.id).await;
            });
        });
    }

    /// `m`, an answer this session got, withdraws an ask shown here: its
    /// prompt closes. The reason, when it was one.
    pub fn withdraw(&self, m: &Message) -> Option<String> {
        let a: AnswerBody = serde_json::from_str(&m.body).ok()?;
        let why = a.withdrawn?;
        let id = m.reply_to.as_deref()?;
        match self.open.lock().unwrap().get(id) {
            Some(Open::Permission(r)) => {
                r.settle(Reply::Reject(None), Answerer::timeout());
            }
            Some(Open::Question(r)) => {
                r.settle(None, Answerer::timeout());
            }
            None => {}
        }
        Some(why)
    }

    /// How many asks are shown now.
    pub fn open(&self) -> usize {
        self.open.lock().unwrap().len()
    }
}

#[cfg(test)]
#[path = "ask_tests.rs"]
mod tests;
