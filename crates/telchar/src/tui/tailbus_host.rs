//! The UI on tailbus (D91, `telchar_core::tailbus_peer`): when tailbus's
//! launcher (`tailbus @NAME telchar`) set `TAILBUS_AGENT`, the UI runs
//! tailbus's MCP server under that name and waits for messages itself. A
//! request, a response or a notice starts a turn in the session shown when
//! it's idle, and waits its turn otherwise, as local bus messages do; a
//! progress note is shown. A request always gets an answer.

use super::app::Entry;
use super::bridge::Ev;
use super::Runner;
use std::time::Duration;
use telchar_core::tailbus_peer::{self as peer, Incoming, Kind};

impl Runner {
    /// Join tailbus under `TAILBUS_AGENT`, unless it's unset or turned
    /// off: start tailbus's MCP server (unless the user's config already
    /// runs one) and the loop that waits for messages.
    pub(super) async fn join_tailbus(&mut self) {
        if self.tailbus_agent.is_some() {
            return;
        }
        let name = match peer::agent(self.loaded.config.tailbus) {
            Ok(Some(n)) => n,
            Ok(None) => return,
            Err(e) => {
                self.app.error(e);
                return;
            }
        };
        let Some(s) = &self.session else { return };
        let model = s.model_spec.clone();
        let server = s.tailbus_server().unwrap_or(peer::SERVER).to_string();
        if !peer::user_has_server(&self.loaded.config.mcp.servers) {
            let cfg = peer::server_config(&peer::bin(), &name, &s.tailbus_billing(), &model);
            if let telchar_core::mcp::Status::Failed(e) = self.mcp.add(peer::SERVER, cfg).await {
                self.app.error(format!(
                    "tailbus: couldn't start `tailbus mcp` for {name}: {e}"
                ));
                return;
            }
        }
        self.tailbus_agent = Some(name.clone());
        self.tailbus_model = Some(model);
        self.app.notice(format!(
            "On tailbus as {name}: other agents can reach this session."
        ));
        self.tailbus_server = Some(server.clone());
        let (mcp, tx) = (self.mcp.clone(), self.tx.clone());
        tokio::spawn(async move { wait_loop(mcp, server, tx).await });
    }

    /// Tell tailbus when the session's model changed (`model_set`).
    pub(super) fn tailbus_follow(&mut self) {
        let (Some(_), Some(s)) = (&self.tailbus_agent, &self.session) else {
            return;
        };
        if self.tailbus_model.as_deref() == Some(s.model_spec.as_str()) {
            return;
        }
        let model = s.model_spec.clone();
        self.tailbus_model = Some(model.clone());
        if let Some(c) = self
            .tailbus_server
            .as_deref()
            .and_then(|n| self.mcp.client(n))
        {
            tokio::spawn(async move {
                // An older tailbus has no model_set: nothing to update.
                let _ = c
                    .call_raw("model_set", serde_json::json!({"model": model}))
                    .await;
            });
        }
    }

    /// A message from another agent over tailbus.
    pub(super) fn on_tailbus(&mut self, m: Incoming) {
        // Delivered at least once: a message already taken isn't run again.
        if !self.tailbus_seen.insert(m.id.clone()) {
            return;
        }
        if peer::starts_turn(&m.kind) {
            self.tailbus_queue.push_back(m);
            self.tailbus_next();
            return;
        }
        let first = m.body.lines().next().unwrap_or("").to_string();
        match m.kind {
            Kind::Progress => self.app.notice(format!("⇄ {} (progress): {first}", m.from)),
            _ => self.app.notice(format!(
                "⇄ {} from {} isn't handled yet: {first}",
                m.kind.as_str(),
                m.from
            )),
        }
    }

    /// Start the next waiting tailbus message's turn, if the session is
    /// free.
    pub(super) fn tailbus_next(&mut self) {
        if self.app.busy
            || self.task.is_some()
            || self.stopping
            || self.session.is_none()
            || self.tailbus_running.is_some()
            || self.bus_running.is_some()
            || self.bus_paused
        {
            return;
        }
        let Some(m) = self.tailbus_queue.pop_front() else {
            return;
        };
        let Some(mut s) = self.session.take() else {
            self.tailbus_queue.push_front(m);
            return;
        };
        if m.kind == Kind::Request {
            if let Err(e) = s.tailbus_allows(&m) {
                self.app
                    .notice(format!("⇄ refused a request from {}: {e}", m.from));
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    s.answer_tailbus(&m, "Refused by the receiving session.")
                        .await;
                    let _ = tx.send(Ev::TailbusRefused(Box::new(s)));
                });
                return;
            }
        }
        let shown = match m.kind {
            Kind::Request => format!("⇄ Request from {}\n{}", m.from, m.body),
            Kind::Response => format!("⇄ Response from {}\n{}", m.from, m.body),
            _ => format!("⇄ {} from {}\n{}", m.kind.as_str(), m.from, m.body),
        };
        self.app.entries.push(Entry::User(shown));
        self.app.start_turn();
        self.app.bus_origin = Some(m.from.clone());
        self.tailbus_running = Some(m.clone());
        let tap = self.remote_start(
            telchar_core::remote::tap::Origin::bus(&m.from),
            Some(&m.body),
        );
        s.set_typed(&m.body);
        let tx = self.tx.clone();
        let cwd = s.cwd.clone();
        self.task = Some(tokio::spawn(async move {
            let mut sink = super::bridge::turn_sink(tx.clone(), cwd, &tap);
            let result = s
                .prompt_from_tailbus(&m, &mut sink)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Ev::Done {
                result,
                session: Box::new(s),
            });
        }));
    }

    /// A refused request was answered: the session is back, and the next
    /// message may go.
    pub(super) fn tailbus_refused(&mut self, s: telchar_core::session::Session) {
        self.session = Some(s);
        self.tailbus_next();
    }

    /// A turn ended: the next tailbus message may go.
    pub(super) fn tailbus_turn_done(&mut self) {
        if self.tailbus_running.take().is_some() {
            self.app.bus_origin = None;
        }
        self.tailbus_follow();
        self.tailbus_next();
    }

    /// The user stopped a turn. The request it answered is told so; waiting messages hold until `/bus resume`, as local
    /// bus messages do, so the user has the session back.
    pub(super) fn tailbus_interrupted(&mut self) {
        if let Some(m) = self.tailbus_running.take() {
            self.app.bus_origin = None;
            // The turn was aborted, so it can't answer: the sender is told
            // here. (If the model had answered already, tailbus refuses
            // this second answer.)
            let client = self
                .tailbus_server
                .as_deref()
                .and_then(|n| self.mcp.client(n));
            if let (Kind::Request, Some(c)) = (&m.kind, client) {
                tokio::spawn(async move {
                    let _ = c
                        .call_raw("msg_send", peer::answer_args(&m, peer::STOPPED))
                        .await;
                });
            }
        }
        if !self.tailbus_queue.is_empty() {
            self.bus_paused = true;
            self.app.notice(format!(
                "⇄ {} tailbus message(s) wait; /bus resume to take them.",
                self.tailbus_queue.len()
            ));
        }
    }
}

/// Wait for tailbus messages until the UI goes away, passing each to it.
/// A failed wait (tailbus's server restarting, the daemon away) backs off
/// and tries again; a tailbus too old to send structured messages is said
/// once, and the loop stops.
async fn wait_loop(
    mcp: std::sync::Arc<telchar_core::mcp::Mcp>,
    server: String,
    tx: tokio::sync::mpsc::UnboundedSender<Ev>,
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        let Some(c) = mcp.client(&server) else {
            if tx.is_closed() {
                return;
            }
            let _ = mcp.restart(&server).await;
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(60));
            continue;
        };
        match peer::wait(&c).await {
            Ok(Some(batch)) => {
                backoff = Duration::from_secs(1);
                for m in batch.messages {
                    if tx.send(Ev::Tailbus(Box::new(m))).is_err() {
                        return;
                    }
                }
                if let Some(why) = batch.paused {
                    let _ = tx.send(Ev::Notice(format!("tailbus: {why}")));
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            }
            Ok(None) => {
                let _ = tx.send(Ev::Notice(
                    "tailbus: this tailbus doesn't send messages Telchar can act on; update tailbus to take requests here.".into(),
                ));
                return;
            }
            Err(_) => {
                if tx.is_closed() {
                    return;
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        }
    }
}
