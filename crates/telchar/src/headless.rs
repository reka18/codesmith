//! `telchar --headless --name NAME` (D91, D101): one long-lived session
//! with no terminal and no UI, on the local bus under `NAME`. `telchar
//! headless` sets it up and its service runs it. It never joins tailbus:
//! `TAILBUS_AGENT` is taken out of its environment at startup, so neither
//! it nor anything it starts sees it, and tailbus's MCP client isn't
//! started. (A tailbus MCP server configured by hand is left alone.)
//!
//! - It stops (exit 1) if a running session already holds the name,
//!   saying which.
//! - It continues the newest session that ran under the name, unless
//!   `--session` picks one, so its context carries over a restart.
//! - It's on the local bus whatever `"bus"` or `TELCHAR_BUS` say: that's
//!   the only way to reach it.
//! - It serves only the user's foreground sessions on this machine
//!   (D101): interactive ones, and background ones the phone host runs. A
//!   request from anything else (another headless agent, a `telchar run`,
//!   a session that doesn't say what it is) is refused with the reason,
//!   and never starts a turn.
//! - Requests queue and run one at a time, each answered.
//! - What would ask (a permission, a question) asks the session whose
//!   request it's serving, over the local bus, and waits for its user's
//!   answer ([`telchar_core::bus::ask`]): until it comes, the sender
//!   cancels or leaves the bus, the agent stops, or `remote.prompt_timeout`
//!   passes, refusing on anything but an answer. With `auto` (a `telchar
//!   headless` agent's asks setting) a permission no rule denies is
//!   approved instead; questions still go to the sender. In a turn no
//!   request started, what would ask is refused.
//! - A request its sender calls off (`cancel`) is dropped if it's still
//!   waiting, or its turn stops where it is (nothing it did is undone, and
//!   nothing is answered), withdrawing an open ask.
//! - It prints one line per message to stderr (the service's log), and
//!   exits on SIGTERM or Ctrl-C, answering the request it was serving.

use anyhow::Result;
use std::path::PathBuf;
use std::sync::Arc;
use telchar_core::bus::{self, client, Kind as BusKind, SessionKind};
use telchar_core::config;
use telchar_core::permission::{Fixed, Reply, Request};
use telchar_core::session::{Options, Session, Sink};

/// The session meta key a headless session's name is kept under. Its
/// value is the name D91 took from tailbus, so an agent keeps its session
/// when it moves to `--name` with the same name.
pub(crate) const META: &str = "tailbus_agent";

/// What a request in progress is told when the agent shuts down.
const SHUTTING_DOWN: &str =
    "The agent was shut down before it finished this request. Send it again once it's back.";

/// What a permission that would ask is answered with: nobody is there.
const REFUSAL: &str = "This is a headless agent: nobody here can approve this request, so it's refused. Do without it, or say in your answer what you couldn't do.";

/// `telchar --headless`'s options.
pub(crate) struct Opts {
    /// The agent's name on the local bus (`--name`, a valid bus name).
    pub name: String,
    pub session: Option<String>,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub any_folder: bool,
    /// Approve every permission request no rule denies, instead of asking
    /// (a `telchar headless` agent whose asks are `auto`).
    pub auto: bool,
    /// `XDG_STATE_HOME` for a broker it starts: a `telchar headless`
    /// agent's `HOME` is its own, and the mailbox stays the user's.
    pub state_home: Option<PathBuf>,
}

/// What a request from anything but a foreground session gets.
pub(crate) fn refusal(name: &str, from: &str, kind: Option<SessionKind>) -> String {
    format!(
        "Refused: the headless agent {name} answers only your foreground Telchar sessions on this machine (interactive, or background sessions the phone started), and {from} is {}.",
        match kind {
            Some(k) => format!("a {} session", k.as_str()),
            None => "not a session that says it's a foreground one".to_string(),
        }
    )
}

/// Whether a request from a sender of `kind` is served (D101): the
/// user's foreground sessions, interactive or phone-started background
/// ones (the maintainer, 2026-12-04).
pub(crate) fn serves(kind: Option<SessionKind>) -> bool {
    matches!(
        kind,
        Some(SessionKind::Interactive | SessionKind::Background)
    )
}

/// Take `TAILBUS_AGENT` out of this process's environment when it runs
/// `--headless`, so no tool, MCP server or child it starts sees it (D101).
/// Call it before any other thread starts: changing the environment races
/// with threads reading it.
pub(crate) fn drop_tailbus_agent() {
    if headless_args(std::env::args_os().skip(1)) {
        std::env::remove_var(telchar_core::tailbus_peer::AGENT_ENV);
    }
}

/// Whether `args` (without the program) run `--headless`: the flag before
/// any `--`.
fn headless_args(args: impl Iterator<Item = std::ffi::OsString>) -> bool {
    args.take_while(|a| a != "--").any(|a| a == "--headless")
}

/// A turn's output: nothing is shown.
struct Quiet;

impl Sink for Quiet {
    fn text(&mut self, _delta: &str) {}
}

fn log(line: impl AsRef<str>) {
    eprintln!("telchar: {}", crate::render::safe(line.as_ref()));
}

/// Run headless in `cwd` until SIGTERM or Ctrl-C.
pub(crate) async fn run(cwd: PathBuf, opts: Opts) -> Result<()> {
    // A headless agent never approves a signing: not even its own work's
    // (D101).
    telchar_core::sign_work::set_headless_process();
    crate::cli::folder_check(&cwd, opts.any_folder)?;
    let loaded = config::load(&cwd)?;
    let name = opts.name;
    let store = crate::cli::open_store()?;
    let resume = match opts.session {
        Some(id) => Some(id),
        None => store.latest_with_meta(META, &name)?,
    };
    let mcp = crate::cli::connect_mcp(&loaded, false).await;
    let asks = bus::ask::Asks::new(bus::ask::ask_timeout(), REFUSAL);
    // The session, new or continued; made again from the store after a
    // turn its request's sender called off.
    let open = |resume: Option<String>| -> Result<Session> {
        let mut s = Session::new(
            &loaded,
            cwd.clone(),
            Options {
                agent: opts.agent.clone(),
                model: opts.model.clone(),
                resume,
                title: Some(format!("{name} (headless)")),
                parent: None,
                id: None,
                questioner: Some(asks.clone()),
                mcp: Some(mcp.clone()),
            },
            if opts.auto {
                Arc::new(Fixed(Reply::Once))
            } else {
                asks.clone()
            },
            Some(crate::cli::open_store()?),
        )?;
        // Never on tailbus, whatever `TAILBUS_AGENT` says (D101).
        s.set_tailbus_server(None);
        // A grant for the session that a secret's guard covers is kept
        // for no one (see `bus::ask`).
        let gate = s.gate_for_bus();
        asks.set_guarded(Box::new(move |a, r| gate.guarded(a, r)));
        Ok(s)
    };
    let mut s = open(resume.clone())?;
    store.set_meta(&s.id, META, Some(&name))?;

    // A running session that holds the name keeps it: an agent nobody can
    // reach by its name is no use, so it stops, saying who has it. (Looked
    // at first: an agent continuing its own session, still running in
    // another process, would be refused the session, not the name.)
    if let Some(holder) = holder_of(&name).await {
        return Err(anyhow::anyhow!(name_taken(&name, Some(&holder), &store)));
    }

    // The local bus, under its name: always, as it's how it's reached.
    // Sessions reach it by this name (`bus_send` to it).
    let mut member = client::session_member(
        &s.id,
        s.title.as_deref(),
        &cwd.display().to_string(),
        &s.agent.id,
        &s.model_spec,
        true,
    );
    member.name = Some(name.clone());
    member.kind = Some(SessionKind::Headless);
    let b = bus::Bus::join(
        member,
        client::Options {
            state_home: opts.state_home.clone(),
            ..Default::default()
        },
    );
    // One that took the name since gets it, and the bus gives this one
    // another: stop the same way.
    if let bus::Joined::On(got) = b.ready(std::time::Duration::from_secs(10)).await {
        if got != name {
            let holder = b
                .peers()
                .await
                .ok()
                .and_then(|p| p.into_iter().find(|p| p.name == name));
            drop(b);
            return Err(anyhow::anyhow!(name_taken(&name, holder.as_ref(), &store)));
        }
    }
    let local_rx = b.incoming();
    asks.set_bus(b.clone());
    s.set_bus(Some(b.clone()));
    let local = Some(b);
    log(format!(
        "{} as {name} in {} (session {}, model {})",
        if resume.is_some() {
            "continuing"
        } else {
            "started"
        },
        cwd.display(),
        s.id,
        s.model_spec
    ));

    let mut stop = Shutdown::new()?;
    asks.set_stop(stop.rx.clone(), SHUTTING_DOWN);
    // Cancels are taken as they come, whatever is running; the rest wait
    // their turn here.
    let cancels = asks.cancels();
    let mut work_rx = local_rx.map(|rx| forward_cancels(rx, cancels.clone(), local.clone()));
    loop {
        tokio::select! {
            m = recv(&mut work_rx) => match m {
                Some(m) => {
                    if m.kind == BusKind::Request && cancels.is_cancelled(&m.id) {
                        log(format!("dropped request {} from {}: its sender called it off", m.id, m.from_name));
                        if let Some(b) = &local {
                            let _ = b.ack(&m.id).await;
                        }
                        cancels.forget(&m.id);
                        continue;
                    }
                    match serve_bus(&mut s, &name, &asks, local.as_ref(), m, &mut stop).await {
                        Served::Done => {}
                        Served::Stopping => break,
                        Served::CalledOff => {
                            // The turn stopped part way: its work stays as
                            // it is; the session is read again from the
                            // store, as the UI does after an interrupt.
                            let id = s.id.clone();
                            drop(s);
                            s = open(Some(id))?;
                            s.set_bus(local.clone());
                        }
                    }
                }
                None => work_rx = None,
            },
            _ = stop.wait() => break,
        }
    }
    log("stopped");
    telchar_core::store::checkpoint(
        &telchar_core::store::default_path(),
        telchar_core::store::CHECKPOINT_WAIT,
    );
    Ok(())
}

/// The running session called `name` on the local bus, if a broker runs
/// and one is.
async fn holder_of(name: &str) -> Option<telchar_core::bus::protocol::Peer> {
    let b = bus::Bus::join(
        telchar_core::bus::protocol::Member {
            role: telchar_core::bus::protocol::Role::Observer,
            session: client::transient_id("observer"),
            name: None,
            title: None,
            project: String::new(),
            agent: String::new(),
            model: String::new(),
            pid: std::process::id(),
            busy: false,
            accepts: false,
            kind: None,
        },
        client::Options {
            start: false,
            reconnect: false,
            ..Default::default()
        },
    );
    if !matches!(
        b.ready(std::time::Duration::from_secs(2)).await,
        bus::Joined::On(_)
    ) {
        return None;
    }
    b.peers().await.ok()?.into_iter().find(|p| p.name == name)
}

/// Why the agent can't run as `name`: `holder`, a running session (a
/// headless agent if its session ran under a name), has it.
fn name_taken(
    name: &str,
    holder: Option<&telchar_core::bus::protocol::Peer>,
    store: &telchar_core::store::Store,
) -> String {
    let who = match holder {
        Some(p) => {
            let kind = match store.meta(&p.session, META).ok().flatten() {
                Some(_) => "headless agent",
                None => "session",
            };
            let project = if p.project.is_empty() {
                String::new()
            } else {
                format!(", in {}", p.project)
            };
            format!("a running {kind} (session {}{project})", p.session)
        }
        None => "another running session".to_string(),
    };
    format!(
        "the name {name} on the local bus is taken by {who}: stop it, or give this agent another --name"
    )
}

/// Pass on the bus's messages but cancels, which mark their requests
/// called off as they come (acknowledged), so a turn serving one stops
/// and one still waiting is dropped.
fn forward_cancels(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<bus::Message>,
    cancels: Arc<bus::ask::Cancels>,
    b: Option<bus::Bus>,
) -> tokio::sync::mpsc::UnboundedReceiver<bus::Message> {
    let (tx, out) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if m.kind == BusKind::Cancel {
                if let Some(r) = &m.reply_to {
                    log(format!("{} called off request {r}", m.from_name));
                    cancels.cancel(r);
                }
                if let Some(b) = &b {
                    let _ = b.ack(&m.id).await;
                }
                continue;
            }
            if tx.send(m).is_err() {
                break;
            }
        }
    });
    out
}

/// How serving a message ended.
enum Served {
    Done,
    /// The agent is shutting down.
    Stopping,
    /// Its sender called the request off part way.
    CalledOff,
}

/// The next local bus message, or never when there's no bus.
async fn recv(
    rx: &mut Option<tokio::sync::mpsc::UnboundedReceiver<bus::Message>>,
) -> Option<bus::Message> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

/// Run a local bus message's turn. `false` when the agent is shutting down.
async fn serve_bus(
    s: &mut Session,
    name: &str,
    asks: &bus::ask::Asks,
    b: Option<&bus::Bus>,
    m: bus::Message,
    stop: &mut Shutdown,
) -> Served {
    let answer = |text: &'static str| {
        let (b, id, hop) = (b.cloned(), m.id.clone(), m.hop);
        async move {
            if let Some(b) = b {
                let _ = b.send("", BusKind::Response, text, Some(&id), hop).await;
                let _ = b.ack(&id).await;
            }
        }
    };
    match m.kind {
        // An ask from a session this agent sent a request: nobody here
        // can answer it.
        BusKind::Ask => {
            if let Some(b) = b {
                bus::ask::decline(b, &m, "a headless agent has nobody to ask").await;
            }
            return Served::Done;
        }
        // An answer to an ask it stopped waiting for.
        BusKind::Answer => {
            if let Some(b) = b {
                let _ = b.ack(&m.id).await;
            }
            return Served::Done;
        }
        _ => {}
    }
    if m.kind == BusKind::Progress {
        log(format!(
            "progress from {}: {}",
            m.from_name,
            m.body.lines().next().unwrap_or("")
        ));
        return Served::Done;
    }
    // Only the user's foreground sessions on this machine (D101).
    if m.kind == BusKind::Request && !serves(m.from_kind) {
        log(format!(
            "refused a request from {} ({})",
            m.from_name,
            m.from_kind.map_or("unknown", SessionKind::as_str)
        ));
        if let Some(b) = b {
            let text = refusal(name, &m.from_name, m.from_kind);
            let _ = b
                .send("", BusKind::Response, &text, Some(&m.id), m.hop)
                .await;
            let _ = b.ack(&m.id).await;
        }
        return Served::Done;
    }
    if m.kind == BusKind::Request {
        let gate = s.gate_for_bus();
        let req = Request {
            action: "bus_receive".into(),
            resources: vec![m.from_name.clone()],
            save: vec![m.from_name.clone()],
            title: format!("Take a request from {}", m.from_name),
            access: None,
        };
        gate.set_origin(Some(m.from_name.clone()));
        let allowed = tokio::task::block_in_place(|| gate.assert(&req));
        gate.set_origin(None);
        if let Err(e) = allowed {
            log(format!("refused a local request from {}: {e}", m.from_name));
            answer("Refused by the receiving session.").await;
            return Served::Done;
        }
    }
    log(format!(
        "local {} {} from {}",
        m.kind.as_str(),
        m.id,
        m.from_name
    ));
    let mut sink = Quiet;
    asks.begin(&m);
    let cancels = asks.cancels();
    let called_off = async {
        if m.kind == BusKind::Request {
            cancels.wait(&m.id).await
        } else {
            std::future::pending().await
        }
    };
    let ended = tokio::select! {
        biased;
        _ = stop.wait() => Ended::Stopping,
        _ = called_off => Ended::CalledOff,
        r = s.prompt_from_bus(&m, &mut sink) => Ended::Done(r),
    };
    asks.end();
    match ended {
        Ended::Done(r) => {
            if let Err(e) = r {
                log(format!("{} failed: {e:#}", m.id));
            }
            if let Some(b) = b {
                let _ = b.ack(&m.id).await;
            }
            cancels.forget(&m.id);
            Served::Done
        }
        // Nothing is answered: the cancel answered it.
        Ended::CalledOff => {
            log(format!(
                "stopped request {}: {} called it off",
                m.id, m.from_name
            ));
            if let Some(b) = b {
                let _ = b.ack(&m.id).await;
            }
            cancels.forget(&m.id);
            Served::CalledOff
        }
        Ended::Stopping => {
            if m.kind == BusKind::Request {
                answer(SHUTTING_DOWN).await;
            }
            Served::Stopping
        }
    }
}

/// How a turn ended.
enum Ended<T> {
    Done(T),
    Stopping,
    CalledOff,
}

/// SIGTERM (a service manager stopping it) or Ctrl-C, watched by a task.
struct Shutdown {
    rx: tokio::sync::watch::Receiver<bool>,
}

impl Shutdown {
    fn new() -> Result<Shutdown> {
        #[cfg(unix)]
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let (tx, rx) = tokio::sync::watch::channel(false);
        tokio::spawn(async move {
            #[cfg(unix)]
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            #[cfg(not(unix))]
            let _ = tokio::signal::ctrl_c().await;
            let _ = tx.send(true);
        });
        Ok(Shutdown { rx })
    }

    async fn wait(&mut self) {
        let _ = self.rx.wait_for(|stop| *stop).await;
    }
}

#[cfg(test)]
mod tests {
    use super::{headless_args, refusal, serves};
    use telchar_core::bus::SessionKind;

    #[test]
    fn only_foreground_senders_are_served() {
        assert!(serves(Some(SessionKind::Interactive)));
        assert!(serves(Some(SessionKind::Background)));
        for k in [Some(SessionKind::Headless), Some(SessionKind::Run), None] {
            assert!(!serves(k), "{k:?}");
        }
    }

    #[test]
    fn the_refusal_says_why() {
        let r = refusal("worker", "other-agent", Some(SessionKind::Headless));
        assert!(r.contains("only your foreground Telchar sessions"), "{r}");
        assert!(r.contains("other-agent is a headless session"), "{r}");
        let r = refusal("worker", "relay", None);
        assert!(
            r.contains("not a session that says it's a foreground one"),
            "{r}"
        );
    }

    fn args(a: &[&str]) -> bool {
        headless_args(a.iter().map(std::ffi::OsString::from))
    }

    #[test]
    fn only_a_headless_run_drops_tailbus_agent() {
        assert!(args(&["--headless", "--name", "a"]));
        assert!(args(&["--name", "a", "--headless"]));
        assert!(!args(&[]));
        assert!(!args(&["run", "hi"]));
        assert!(!args(&["--headless-x"]));
        assert!(!args(&["run", "--", "--headless"]));
    }
}
