//! `telchar --headless --name NAME` (D91, D101): one long-lived session
//! with no terminal and no UI, on the local bus under `NAME`. `telchar
//! headless` sets it up and its service runs it. It never joins tailbus:
//! `TAILBUS_AGENT` is ignored and tailbus's MCP client isn't started.
//!
//! - It continues the newest session that ran under the name, unless
//!   `--session` picks one, so its context carries over a restart.
//! - It's on the local bus whatever `"bus"` or `TELCHAR_BUS` say: that's
//!   the only way to reach it.
//! - Requests queue and run one at a time, each answered.
//! - Nobody is there to approve anything: a permission that would ask is
//!   refused, as in an unattended `telchar run`.
//! - It prints one line per message to stderr (the service's log), and
//!   exits on SIGTERM or Ctrl-C, answering the request it was serving.

use anyhow::Result;
use std::path::PathBuf;
use std::sync::Arc;
use telchar_core::bus::{self, client, Kind as BusKind};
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
    let name = opts.name;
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
        Arc::new(Fixed(Reply::Reject(Some(REFUSAL.into())))),
        Some(crate::cli::open_store()?),
    )?;
    // Never on tailbus, whatever `TAILBUS_AGENT` says (D101).
    s.set_tailbus_server(None);
    store.set_meta(&s.id, META, Some(&name))?;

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
    let b = bus::Bus::join(member, client::Options::default());
    {
        // A running session that already holds the name keeps it, and the
        // bus gives this one another: say so in the log.
        let (b, name) = (b.clone(), name.clone());
        tokio::spawn(async move {
            if let bus::Joined::On(got) = b.ready(std::time::Duration::from_secs(10)).await {
                if got != name {
                    log(format!(
                        "another running session is called {name} on the local bus: this agent is {got} until it's free"
                    ));
                }
            }
        });
    }
    let mut local_rx = b.incoming();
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
    loop {
        tokio::select! {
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
        biased;
        _ = stop.wait() => None,
        r = s.prompt_from_bus(&m, &mut sink) => Some(r),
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
