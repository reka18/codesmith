//! `telchar __agent NAME` (D101): what a headless agent's login service
//! runs. It reads the agent's `agent.json`, makes its environment the
//! agent's ([`telchar_core::agents::launch`]: its own `HOME`, `GNUPGHOME`
//! when it has a key, the saved `PATH`, no `TAILBUS_AGENT`), starts its
//! `gpg-agent` when it has a key, then runs the headless session in its
//! working folder, on the local bus whatever config or `TELCHAR_BUS` say.
//!
//! The agent's settings were applied when its answers were saved (its own
//! config, `AGENTS.md` and git config are generated then), so nothing here
//! writes to its folder.
//!
//! The environment is set before any thread starts ([`prepare`], from
//! `main`), so it's this process's own; then [`run`] serves.
//!
//! PLACEHOLDER (until the bridge removal's `telchar --headless --name NAME`
//! lands): [`run`] has its own local-bus loop, shaped on `headless.rs`'s.
//! Once `--headless` takes `--name`, it should call that code path with
//! the agent's name (passed explicitly) and the foreground-only check.

use anyhow::{anyhow, Result};
use std::sync::Arc;
use telchar_core::agents::{self, Launch};
use telchar_core::bus::{self, client, Kind as BusKind, SessionKind};
use telchar_core::config;
use telchar_core::permission::{Asker, Fixed, Reply, Request};
use telchar_core::session::{Options, Session, Sink};

/// The session meta key an agent's session is kept under, so a restart
/// continues it.
pub(crate) const META: &str = "headless_agent";

/// What an ask gets when nobody can answer it (asks = sender, until asks
/// reach the sending session over the bus).
const NOBODY: &str = "Nobody can answer this here: the headless agent's asks can't reach the session that sent the request yet. Carry on without it, or say in your answer what couldn't be done.";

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

fn log(line: impl AsRef<str>) {
    eprintln!(
        "telchar {}: {}",
        agents::CHILD_ARG,
        crate::render::safe(line.as_ref())
    );
}

/// When started as `telchar __agent NAME`: read the agent, make this
/// process's environment its own and go to its folder. Call before any
/// thread starts. Exits on a failure (the service manager retries).
pub fn prepare() -> Option<Launch> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) != Some(agents::CHILD_ARG) {
        return None;
    }
    match prepare_named(args.get(2).map(String::as_str)) {
        Ok(l) => Some(l),
        Err(e) => {
            log(e);
            std::process::exit(1);
        }
    }
}

fn prepare_named(name: Option<&str>) -> Result<Launch, String> {
    let name = name.ok_or("usage: telchar __agent NAME")?;
    // The user's folders first, before HOME becomes the agent's.
    let user = agents::UserDirs::here().ok_or("can't find your home folder")?;
    let root = user.data.join("agents");
    let a = agents::load(&root, name)?;
    let layout = agents::Layout::new(&root, name)?;
    let l = agents::launch(&a, &layout, &user);
    agents::apply(&l);
    if l.gpg_first {
        if let Err(e) = agents::start_gpg_agent() {
            log(format!("{e} (signing will fail until it starts)"));
        }
    }
    std::env::set_current_dir(&l.cwd).map_err(|e| format!("{}: {e}", l.cwd.display()))?;
    if l.read_only {
        telchar_core::permission::set_read_only();
    }
    log(format!(
        "{name}: telchar {} in {}",
        l.args().join(" "),
        l.cwd.display()
    ));
    Ok(l)
}

/// A turn's output: nothing is shown.
struct Quiet;

impl Sink for Quiet {
    fn text(&mut self, _delta: &str) {}
}

/// Serve the agent's requests on the local bus until SIGTERM.
pub async fn run(l: Launch) -> i32 {
    telchar_core::providers::claude_agent::use_saved_token();
    match serve(l).await {
        Ok(()) => 0,
        Err(e) => {
            log(format!("{e:#}"));
            1
        }
    }
}

async fn serve(l: Launch) -> Result<()> {
    let cwd = l.cwd.canonicalize()?;
    let name = l.name.clone();
    let loaded = config::load(&cwd)?;
    let store = crate::cli::open_store()?;
    let resume = store.latest_with_meta(META, &name)?;
    let mcp = crate::cli::connect_mcp(&loaded, false).await;
    let asker: Arc<dyn Asker> = if l.auto {
        Arc::new(Fixed(Reply::Once))
    } else {
        Arc::new(Fixed(Reply::Reject(Some(NOBODY.into()))))
    };
    let mut s = Session::new(
        &loaded,
        cwd.clone(),
        Options {
            agent: l.agent.clone(),
            model: l.model.clone(),
            resume: resume.clone(),
            title: Some(format!("{name} (headless)")),
            parent: None,
            id: None,
            questioner: None,
            mcp: Some(mcp.clone()),
        },
        asker,
        Some(crate::cli::open_store()?),
    )?;
    store.set_meta(&s.id, META, Some(&name))?;
    // On the local bus whatever config or TELCHAR_BUS say (D101).
    let mut member = client::session_member(
        &s.id,
        s.title.as_deref(),
        &cwd.display().to_string(),
        &s.agent.id,
        &s.model_spec,
        true,
    );
    member.kind = Some(SessionKind::Headless);
    // Its own name on the bus; never shared to relays (it isn't on tailbus).
    member.name = Some(name.clone());
    // A broker it starts keeps the user's mailbox, not one in its HOME.
    let state_home = telchar_core::agents::user_state_dir()
        .parent()
        .map(std::path::Path::to_path_buf);
    let b = bus::Bus::join(
        member,
        client::Options {
            state_home,
            ..Default::default()
        },
    );
    let mut rx = b
        .incoming()
        .ok_or_else(|| anyhow!("the local bus gave no incoming messages"))?;
    s.set_bus(Some(b.clone()));
    log(format!(
        "{} {name} in {} (session {}, model {})",
        if resume.is_some() {
            "continuing"
        } else {
            "started"
        },
        cwd.display(),
        s.id,
        s.model_spec
    ));
    #[cfg(unix)]
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        #[cfg(unix)]
        let stop = term.recv();
        #[cfg(not(unix))]
        let stop = std::future::pending::<Option<()>>();
        tokio::select! {
            _ = stop => break,
            _ = tokio::signal::ctrl_c() => break,
            m = rx.recv() => match m {
                Some(m) => serve_one(&mut s, &b, &name, m).await,
                None => break,
            },
        }
    }
    log(format!("{name} stopped"));
    telchar_core::store::checkpoint(
        &telchar_core::store::default_path(),
        telchar_core::store::CHECKPOINT_WAIT,
    );
    Ok(())
}

/// Answer request `m` with `text`, and mark it handled.
async fn answer(b: &bus::Bus, m: &bus::Message, text: &str) {
    let _ = b
        .send("", BusKind::Response, text, Some(&m.id), m.hop)
        .await;
    let _ = b.ack(&m.id).await;
}

async fn serve_one(s: &mut Session, b: &bus::Bus, name: &str, m: bus::Message) {
    if m.kind != BusKind::Request {
        log(format!(
            "{} from {}: {}",
            m.kind.as_str(),
            m.from_name,
            m.body.lines().next().unwrap_or("")
        ));
        let _ = b.ack(&m.id).await;
        return;
    }
    // Only the user's foreground sessions on this machine (D101).
    if !serves(m.from_kind) {
        log(format!(
            "refused a request from {} ({})",
            m.from_name,
            m.from_kind.map_or("unknown", SessionKind::as_str)
        ));
        answer(b, &m, &refusal(name, &m.from_name, m.from_kind)).await;
        return;
    }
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
        log(format!("refused a request from {}: {e}", m.from_name));
        answer(b, &m, "Refused by the receiving session.").await;
        return;
    }
    log(format!("request {} from {}", m.id, m.from_name));
    if let Err(e) = s.prompt_from_bus(&m, &mut Quiet).await {
        log(format!("{} failed: {e:#}", m.id));
    }
    let _ = b.ack(&m.id).await;
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
