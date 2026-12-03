//! `telchar --headless` (D91): one long-lived session with no terminal and
//! no UI, on tailbus under the name tailbus's launcher gave it
//! (`tailbus @NAME telchar --headless`, which also writes the launchd or
//! systemd service), and on the local bus under the same name.
//!
//! - It continues the newest session that ran under the name, unless
//!   `--session` picks one, so its context carries over a restart.
//! - Requests from either bus queue and run one at a time, each answered.
//! - Nobody is there to approve anything: a permission that would ask is
//!   refused, as in an unattended `telchar run`.
//! - It prints one line per message to stderr (the service's log), and
//!   exits on SIGTERM or Ctrl-C, answering the request it was serving.

use anyhow::{anyhow, Result};
use std::path::PathBuf;
use std::sync::Arc;
use telchar_core::bus::{self, client, Kind as BusKind};
use telchar_core::config;
use telchar_core::permission::{Asker, Reply, Request};
use telchar_core::session::{Options, Session, Sink};
use telchar_core::tailbus_peer::{self as peer, Kind};

/// The session meta key a headless session's tailbus name is kept under.
pub(crate) const META: &str = "tailbus_agent";

/// What a request in progress is told when the agent shuts down.
const SHUTTING_DOWN: &str =
    "The agent was shut down before it finished this request. Send it again once it's back.";

/// `telchar --headless`'s options.
pub(crate) struct Opts {
    pub session: Option<String>,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub any_folder: bool,
}

/// Refuses every permission that would ask: nobody is there.
struct Unattended;

impl Asker for Unattended {
    fn ask(&self, _req: &Request) -> Reply {
        Reply::Reject(Some(
            "This is a headless agent: nobody is here to approve this request, so it's refused. Do without it, or say in your answer what you couldn't do.".into(),
        ))
    }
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
    crate::cli::folder_check(&cwd, opts.any_folder)?;
    let loaded = config::load(&cwd)?;
    let name = peer::agent(loaded.config.tailbus)
        .map_err(|e| anyhow!(e))?
        .ok_or_else(|| {
            anyhow!("--headless runs a session on tailbus: start it with `tailbus @NAME telchar --headless`")
        })?;
    let store = crate::cli::open_store()?;
    let resume = match opts.session {
        Some(id) => Some(id),
        None => store.latest_with_meta(META, &name)?,
    };
    let mcp = crate::cli::connect_mcp(&loaded, false).await;
    let mut s = Session::new(
        &loaded,
        cwd.clone(),
        Options {
            agent: opts.agent,
            model: opts.model,
            resume: resume.clone(),
            title: Some(format!("{name} (headless)")),
            parent: None,
            id: None,
            questioner: None,
            mcp: Some(mcp.clone()),
        },
        Arc::new(Unattended),
        Some(crate::cli::open_store()?),
    )?;
    store.set_meta(&s.id, META, Some(&name))?;
    let server = s.tailbus_server().unwrap_or(peer::SERVER).to_string();
    let billing = s.tailbus_billing();
    peer::join(
        &mcp,
        &loaded.config.mcp.servers,
        &name,
        &billing,
        &s.model_spec,
    )
    .await
    .map_err(|e| anyhow!("tailbus: {e}"))?;
    s.set_tailbus_server(Some(server.clone()));
    let (wtx, mut tailbus) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(peer::wait_loop(mcp.clone(), server, wtx));

    // The local bus, under the same name when it's one the bus takes.
    let mut local = None;
    let mut local_rx = None;
    if bus::enabled(&loaded.config) {
        let member = client::session_member(
            &s.id,
            s.title.as_deref(),
            &cwd.display().to_string(),
            &s.agent.id,
            &s.model_spec,
            true,
        );
        let b = bus::Bus::join(member, client::Options::default());
        if bus::protocol::valid_name(&name) {
            let (b, name) = (b.clone(), name.clone());
            tokio::spawn(async move {
                if let Err(e) = b.share(&name).await {
                    log(format!(
                        "couldn't take the name {name} on the local bus: {e}"
                    ));
                }
            });
        }
        local_rx = b.incoming();
        s.set_bus(Some(b.clone()));
        local = Some(b);
    }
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
    loop {
        tokio::select! {
            e = tailbus.recv() => match e {
                Some(peer::Event::Message(m)) => {
                    if !serve_tailbus(&mut s, *m, &mut stop).await {
                        break;
                    }
                }
                Some(peer::Event::Paused(why)) => log(format!("tailbus: {why}")),
                Some(peer::Event::TooOld) => log(peer::TOO_OLD),
                // The loop only ends when it's too old; the local bus may
                // still bring requests.
                None => {}
            },
            m = recv(&mut local_rx) => match m {
                Some(m) => {
                    if !serve_bus(&mut s, local.as_ref(), m, &mut stop).await {
                        break;
                    }
                }
                None => local_rx = None,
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

/// The next local bus message, or never when there's no bus.
async fn recv(
    rx: &mut Option<tokio::sync::mpsc::UnboundedReceiver<bus::Message>>,
) -> Option<bus::Message> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

/// Run a tailbus message's turn. `false` when the agent is shutting down.
async fn serve_tailbus(s: &mut Session, m: peer::Incoming, stop: &mut Shutdown) -> bool {
    if !peer::starts_turn(&m.kind) {
        let first = m.body.lines().next().unwrap_or("");
        log(format!("{} from {}: {first}", m.kind.as_str(), m.from));
        return true;
    }
    if m.kind == Kind::Request {
        if let Err(e) = s.tailbus_allows(&m) {
            log(format!("refused a request from {}: {e}", m.from));
            s.answer_tailbus(&m, "Refused by the receiving agent.")
                .await;
            return true;
        }
    }
    log(format!("{} {} from {}", m.kind.as_str(), m.id, m.from));
    let mut sink = Quiet;
    let ended = tokio::select! {
        r = s.prompt_from_tailbus(&m, &mut sink) => Some(r),
        _ = stop.wait() => None,
    };
    match ended {
        Some(Ok(())) => {
            log(format!("done with {}", m.id));
            true
        }
        Some(Err(e)) => {
            log(format!("{} failed: {e:#}", m.id));
            true
        }
        None => {
            if m.kind == Kind::Request {
                s.answer_tailbus(&m, SHUTTING_DOWN).await;
            }
            false
        }
    }
}

/// Run a local bus message's turn. `false` when the agent is shutting down.
async fn serve_bus(
    s: &mut Session,
    b: Option<&bus::Bus>,
    m: bus::Message,
    stop: &mut Shutdown,
) -> bool {
    let answer = |text: &'static str| {
        let (b, id, hop) = (b.cloned(), m.id.clone(), m.hop);
        async move {
            if let Some(b) = b {
                let _ = b.send("", BusKind::Response, text, Some(&id), hop).await;
                let _ = b.ack(&id).await;
            }
        }
    };
    if m.kind == BusKind::Progress {
        log(format!(
            "progress from {}: {}",
            m.from_name,
            m.body.lines().next().unwrap_or("")
        ));
        return true;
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
            return true;
        }
    }
    log(format!(
        "local {} {} from {}",
        m.kind.as_str(),
        m.id,
        m.from_name
    ));
    let mut sink = Quiet;
    let ended = tokio::select! {
        r = s.prompt_from_bus(&m, &mut sink) => Some(r),
        _ = stop.wait() => None,
    };
    match ended {
        Some(r) => {
            if let Err(e) = r {
                log(format!("{} failed: {e:#}", m.id));
            }
            if let Some(b) = b {
                let _ = b.ack(&m.id).await;
            }
            true
        }
        None => {
            if m.kind == BusKind::Request {
                answer(SHUTTING_DOWN).await;
            }
            false
        }
    }
}

/// SIGTERM (a service manager stopping it) or Ctrl-C.
struct Shutdown {
    #[cfg(unix)]
    term: tokio::signal::unix::Signal,
}

impl Shutdown {
    fn new() -> Result<Shutdown> {
        Ok(Shutdown {
            #[cfg(unix)]
            term: tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?,
        })
    }

    async fn wait(&mut self) {
        #[cfg(unix)]
        tokio::select! {
            _ = self.term.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
    }
}
