//! `telchar remote`: list and revoke devices, and start, stop or look at
//! the gateway. See `docs/remote.md`.
//!
//! A phone pairs only from a session (D81): `/mobile` in the TUI runs the
//! hidden `telchar remote mobile`, which shows the QR code or, when a phone
//! is already paired, shows the session on it at once. Only `mobile` and
//! `start` (the opt-ins) start the gateway or touch the network; `id`,
//! `status`, `devices` and `revoke` never do.

use crate::pair_tty::{self, Offer, Outcome, Tty};
use anyhow::{anyhow, Context, Result};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use telchar_core::remote::{self, control, key, settings, store};

#[derive(clap::Subcommand)]
pub enum RemoteCmd {
    /// What `/mobile` runs in session `session` (D81): with a phone
    /// paired, show the session on it at once; with none, or with
    /// `--pair`, show a QR code to pair a phone with it. Turns remote
    /// access on. Hidden: pairing is only from a session, with /mobile.
    #[command(hide = true)]
    Mobile {
        /// The session (its id).
        #[arg(long)]
        session: String,
        /// The session's title to show, instead of reading it from the
        /// session store.
        #[arg(long)]
        title: Option<String>,
        /// Show a QR code even when a phone is paired (`/mobile pair`).
        #[arg(long)]
        pair: bool,
    },
    /// List the paired devices.
    Devices {
        /// Include revoked devices.
        #[arg(long)]
        all: bool,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Revoke a device: it's no longer paired and its connections close.
    Revoke {
        /// The device: its id, a prefix of it (4 characters or more), or
        /// its name.
        device: String,
    },
    /// Start the gateway, turning remote access on.
    Start,
    /// Stop the gateway.
    Stop,
    /// Move the gateway to a new random port (and restart it if it runs).
    /// Phones learn the new one from the machine (`/v1/machine`).
    NewPort,
    /// Print this machine's node id.
    Id,
    /// Whether the gateway runs, and what it's doing.
    Status {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// The gateway's connection log: each phone's connections (when, the
    /// path, paired or not, and how they ended), and its start, port,
    /// relay and stop.
    Log {
        /// How many of the latest lines.
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: usize,
        /// Keep printing new lines as they come (Ctrl-C stops).
        #[arg(short, long)]
        follow: bool,
    },
}

pub async fn run(what: RemoteCmd) -> Result<()> {
    match what {
        RemoteCmd::Mobile {
            session,
            title,
            pair,
        } => mobile(session, title, pair).await,
        RemoteCmd::Devices { all, json } => devices(all, json),
        RemoteCmd::Revoke { device } => revoke(&device).await,
        RemoteCmd::Start => start().await,
        RemoteCmd::Stop => stop().await,
        RemoteCmd::NewPort => new_port().await,
        RemoteCmd::Id => {
            let k = key::load_or_create(&remote::key_path())?;
            println!("{}", key::node_id(&k));
            Ok(())
        }
        RemoteCmd::Status { json } => status(json).await,
        RemoteCmd::Log { lines, follow } => log(lines, follow).await,
    }
}

/// `telchar remote log`.
async fn log(lines: usize, follow: bool) -> Result<()> {
    use telchar_core::remote::gwlog;
    let path = gwlog::default_path();
    let shown = gwlog::tail(&path, lines);
    if shown.is_empty() && !follow {
        println!("No gateway log yet ({}).", path.display());
        return Ok(());
    }
    for l in &shown {
        println!("{}", crate::render::safe(l));
    }
    if !follow {
        return Ok(());
    }
    let mut seen = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if len < seen {
            // Rotated: start again from the top of the new file.
            seen = 0;
        }
        if len > seen {
            use std::io::{Read, Seek};
            if let Ok(mut f) = std::fs::File::open(&path) {
                let _ = f.seek(std::io::SeekFrom::Start(seen));
                let mut new = String::new();
                let _ = f.read_to_string(&mut new);
                for l in new.lines() {
                    println!("{}", crate::render::safe(l));
                }
            }
            seen = len;
        }
    }
}

fn launch() -> Result<control::Launch> {
    Ok(control::Launch {
        program: std::env::current_exe().context("finding this program")?,
        version: env!("CARGO_PKG_VERSION").to_string(),
    })
}

/// Turn `remote.enabled` on in the global config, saying so when it
/// changes; the settings after.
fn opt_in() -> Result<settings::Settings> {
    let dir = telchar_core::paths::config_dir();
    let s = settings::load_from(&dir).map_err(|e| anyhow!(e))?;
    if telchar_core::config::global_disabled() {
        anyhow::bail!(
            "remote access needs your global config, which $TELCHAR_DISABLE_GLOBAL_CONFIG turns off"
        );
    }
    if !s.enabled {
        let path = settings::save_enabled(&dir, true)?;
        eprintln!(
            "Remote access is on (\"remote\": {{\"enabled\": true}} in {}).",
            path.display()
        );
    }
    Ok(settings::Settings { enabled: true, ..s })
}

/// Start the gateway if it isn't running, an older one included, or one
/// that died and left its files behind (D85): every `/mobile` and
/// `telchar remote start` does. It's an opt-in, so a `telchar remote stop`
/// no longer holds the sessions back. A gateway that can't start is said
/// plainly, with why and what to do.
async fn ensure() -> Result<(PathBuf, control::Registration)> {
    let dir = remote::dir()?;
    let _ = std::fs::remove_file(dir.join(remote::STOPPED));
    let reg = control::ensure(&dir, &launch()?)
        .await
        .map_err(|e| anyhow!(cant_start(&e.to_string())))?;
    Ok((dir, reg))
}

/// What a gateway that can't start says: why, and what to do.
pub(crate) fn cant_start(why: &str) -> String {
    format!(
        "couldn't start the remote-access gateway, so a phone can't reach this machine: {why}. Fix that and run /mobile again (or `telchar remote start`); `telchar remote status` shows how it stands."
    )
}

async fn start() -> Result<()> {
    opt_in()?;
    let (dir, reg) = ensure().await?;
    println!("The gateway is running (pid {}).", reg.pid);
    println!("Node id: {}", reg.node_id);
    if let Some(s) = control::status(&dir).await {
        println!("Relay: {}", s.home_relay.unwrap_or(s.relay));
    }
    println!("It runs while a device is paired; pair one with /mobile in a session.");
    Ok(())
}

/// `telchar remote new-port` (D94): forget the kept ports, so the next
/// start takes fresh random ones; restart a running gateway now.
async fn new_port() -> Result<()> {
    let ports = remote::ports::default_path();
    let old = remote::ports::load(&ports);
    match std::fs::remove_file(&ports) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(anyhow!("removing {}: {e}", ports.display())),
    }
    let dir = remote::dir_path()?;
    if control::status(&dir).await.is_none() {
        println!("The gateway takes a new port the next time it starts.");
        return Ok(());
    }
    match control::call(&dir, control::Request::Stop { version: None }).await? {
        control::Frame::Ok => {}
        control::Frame::Error { message } => return Err(anyhow!(message)),
        f => return Err(anyhow!("the gateway said {f:?}")),
    }
    // Wait for it to let go of the old port, then start it again.
    for _ in 0..50 {
        if control::status(&dir).await.is_none() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let (_, reg) = ensure().await?;
    let now = remote::ports::load(&ports);
    println!(
        "The gateway moved from port {} to {} (pid {}). Phones pick up the new one when they next connect, through the relay if their saved route no longer works.",
        old.v4, now.v4, reg.pid
    );
    Ok(())
}

async fn stop() -> Result<()> {
    let dir = remote::dir_path()?;
    // Stopped on purpose: the sessions leave it stopped until /mobile or
    // `telchar remote start` (D85).
    if dir.is_dir() {
        let _ = telchar_core::paths::write_private(&dir.join(remote::STOPPED), b"");
    }
    if control::status(&dir).await.is_none() {
        println!("The gateway isn't running.");
        return Ok(());
    }
    match control::call(&dir, control::Request::Stop { version: None }).await? {
        control::Frame::Ok => {
            println!("The gateway stopped.");
            Ok(())
        }
        control::Frame::Error { message } => Err(anyhow!(message)),
        f => Err(anyhow!("the gateway said {f:?}")),
    }
}

async fn status(json: bool) -> Result<()> {
    let dir = remote::dir_path()?;
    let s = settings::load();
    let running = control::status(&dir).await;
    let devices = paired_devices()?.len();
    let running_is_none = running.is_none();
    if json {
        let v = serde_json::json!({
            "enabled": s.as_ref().map(|s| s.enabled).unwrap_or(false),
            "settings_error": s.as_ref().err(),
            "running": running.is_some(),
            "gateway": running,
            "devices": devices,
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    match &s {
        Ok(s) => println!(
            "Remote access: {}",
            if s.enabled { "on" } else { "off (the default)" }
        ),
        Err(e) => println!("Remote access: the settings are wrong: {e}"),
    }
    match running {
        Some(g) => {
            println!("Gateway: running (pid {}, Telchar {})", g.pid, g.version);
            println!("Node id: {}", g.node_id);
            match g.home_relay {
                Some(r) => println!("Relay: {r} (connected)"),
                None => println!("Relay: {} (not connected)", g.relay),
            }
            if !g.addrs.is_empty() {
                println!("Direct addresses: {}", g.addrs.join(", "));
            }
            println!("Connections: {}", g.connections);
            if g.pairing {
                println!("A pairing dialog is open.");
            }
        }
        None => println!("Gateway: not running"),
    }
    println!("Paired devices: {devices}");
    let enabled = s.as_ref().is_ok_and(|s| s.enabled);
    if let Some(n) = control::not_running_notice(enabled, running_is_none, devices) {
        println!("{n}");
    }
    Ok(())
}

/// The paired devices, without creating `remote.db` when there is none.
fn paired_devices() -> Result<Vec<store::Device>> {
    let p = remote::db_path();
    if !p.exists() {
        return Ok(vec![]);
    }
    store::Store::open(&p)?.devices(false)
}

fn devices(all: bool, json: bool) -> Result<()> {
    let p = remote::db_path();
    let list = if p.exists() {
        store::Store::open(&p)?.devices(all)?
    } else {
        vec![]
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    if list.is_empty() {
        println!("No devices are paired. Pair one with /mobile in a session.");
        return Ok(());
    }
    for d in list {
        let when = chrono::DateTime::from_timestamp_millis(d.paired)
            .map(|t| t.format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        let state = match d.revoked {
            Some(_) => " (revoked)",
            None => "",
        };
        println!(
            "{}  {} ({}), paired {when}{state}",
            key::short(&d.id),
            d.name,
            d.platform
        );
        for g in d.grants {
            println!("    control: {}", g.session);
        }
        if d.unlock_key.is_some() {
            println!("    unlock passkey registered");
        }
    }
    Ok(())
}

async fn revoke(query: &str) -> Result<()> {
    let dir = remote::dir_path()?;
    if control::status(&dir).await.is_some() {
        // The gateway revokes it and closes its connections.
        return match control::call(
            &dir,
            control::Request::Revoke {
                device: query.to_string(),
            },
        )
        .await?
        {
            control::Frame::Ok => {
                println!("Revoked. Its connections are closed.");
                Ok(())
            }
            control::Frame::Error { message } => Err(anyhow!(message)),
            f => Err(anyhow!("the gateway said {f:?}")),
        };
    }
    let p = remote::db_path();
    if !p.exists() {
        anyhow::bail!("no paired device is {query:?}");
    }
    let s = store::Store::open(&p)?;
    let d = s.find(query)?;
    s.revoke(&d.id)?;
    s.audit(Some(&d.id), "revoked", None, None)?;
    println!("Revoked {} ({}).", d.name, key::short(&d.id));
    Ok(())
}

/// The title of session `id`, from the session store.
fn session_title(id: &str) -> Result<Option<String>> {
    title_in(&telchar_core::store::location(), id)
}

/// The title of session `id` in the session database at `loc`, which
/// is only read: a missing one is said, not created (D73).
fn title_in(loc: &telchar_core::store::Location, id: &str) -> Result<Option<String>> {
    use crate::sessionctl;
    let Some(s) = sessionctl::open_existing(loc)? else {
        return Err(anyhow!(
            "there's no session {}: {}",
            sessionctl::one_line(id),
            sessionctl::missing(loc)
        ));
    };
    match s.get(id)? {
        Some(info) => Ok(info.title),
        None => Err(anyhow!("there's no session {}", sessionctl::one_line(id))),
    }
}

/// `"A"`, `"A" and "B"`, `"A", "B" and "C"`: device names for a sentence.
pub fn names(list: &[String]) -> String {
    let q: Vec<String> = list
        .iter()
        .map(|n| format!("\"{}\"", remote::link::printable(n)))
        .collect();
    match q.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `/mobile` in session `session` (D81): with a phone paired (and no
/// `pair`), show the session on every paired phone at once, since typing
/// /mobile at this terminal is the consent; otherwise show a QR code and
/// ask the terminal to confirm the phone that scans it.
async fn mobile(session: String, title: Option<String>, pair: bool) -> Result<()> {
    // The terminal first: with none, nothing starts and nothing is shared
    // (P10), so an agent's commands can't show a session on a phone.
    let mut tty = Tty::open().map_err(|_| {
        anyhow!(
            "/mobile needs you at a terminal: it's read from the terminal, never from piped input. Run /mobile in Telchar in one."
        )
    })?;
    let title = match title {
        Some(t) => Some(t),
        None => session_title(&session)?,
    };
    opt_in()?;
    let (dir, _) = ensure().await?;
    if !pair && !paired_devices()?.is_empty() {
        match control::call(
            &dir,
            control::Request::Share {
                session: session.clone(),
            },
        )
        .await?
        {
            control::Frame::Shared { devices } if !devices.is_empty() => {
                let msg = format!("This session now shows on {}.", names(&devices));
                use std::io::Write;
                let mut out = tty.writer()?;
                let _ = writeln!(out, "{msg}");
                if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
                    println!("{msg}");
                }
                return Ok(());
            }
            // Revoked meanwhile: pair one instead.
            control::Frame::Shared { .. } => {}
            control::Frame::Error { message } => return Err(anyhow!(message)),
            f => return Err(anyhow!("the gateway said {f:?}")),
        }
    }
    let mut conn = control::connect(
        &dir,
        control::Request::Pair(control::PairRequest {
            session: Some(session.clone()),
            title: title.clone(),
        }),
    )
    .await?;
    let mut out = tty.writer()?;
    let size = pair_tty::tty_size(&out);
    tty.raw()?;
    tty.flush_input();
    let stop = Arc::new(AtomicBool::new(false));
    let (mut keys, reader) = pair_tty::key_thread(tty, stop.clone());
    let offer = Offer { session, title };
    let graphics = pair_tty::Graphics::detect();
    let r = pair_tty::run(&mut conn, &offer, &mut keys, &mut out, size, graphics).await;
    stop.store(true, Ordering::SeqCst);
    drop(keys);
    use std::io::Write;
    let _ = write!(out, "\r\x1b[2K\x1b[0m");
    let _ = out.flush();
    // The key thread puts the terminal back as it ends.
    let _ = reader.join();
    match r? {
        Outcome::Paired { name, .. } => {
            let msg = format!(
                "Paired \"{}\": this session now shows on it. /mobile in another session adds that one.",
                remote::link::printable(&name)
            );
            let _ = writeln!(out, "\x1b[2J\x1b[H{msg}");
            if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
                println!("{msg}");
            }
        }
        Outcome::Closed => {
            let _ = writeln!(out, "\x1b[2J\x1b[HPairing closed.");
        }
        Outcome::Replaced => {
            let _ = writeln!(
                out,
                "\x1b[2J\x1b[HPairing moved to another window (only one can be open)."
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{names, title_in};

    #[test]
    fn device_names_read_as_a_sentence() {
        let n = |l: &[&str]| names(&l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(n(&[]), "");
        assert_eq!(n(&["My iPhone"]), "\"My iPhone\"");
        assert_eq!(n(&["A", "B"]), "\"A\" and \"B\"");
        assert_eq!(n(&["A", "B", "C"]), "\"A\", \"B\" and \"C\"");
        // A hostile name can't move the cursor.
        assert!(!n(&["\u{1b}[2Jx"]).contains('\u{1b}'));
    }
    use telchar_core::store::{Info, Location, Store};

    fn at(path: std::path::PathBuf) -> Location {
        Location {
            path,
            from_env: true,
        }
    }

    /// Regression: `/mobile`'s pairing looked the title up through
    /// a database it created, then said there was no session.
    #[test]
    fn a_missing_database_is_named_and_not_created() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("ünï \u{202e}run/telchar.db");
        let e = title_in(&at(path.clone()), "ses_x\nfake").unwrap_err();
        let e = format!("{e:#}");
        assert!(
            e.starts_with("there's no session ses_x\\nfake: there's no session database at "),
            "{e}"
        );
        assert!(e.contains("(set by TELCHAR_DB)"), "{e}");
        assert!(!e.contains('\n') && !e.contains('\u{202e}'), "{e:?}");
        assert!(!path.exists());
        assert!(!path.parent().unwrap().exists());
    }

    #[test]
    fn an_existing_database_gives_the_title_or_says_there_is_no_session() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("telchar.db");
        Store::open(&path)
            .unwrap()
            .create(&Info {
                id: "ses_a".into(),
                directory: "/p".into(),
                title: Some("Täst".into()),
                agent: "build".into(),
                model: "fake/m".into(),
                parent_id: None,
                created: 1,
                updated: 1,
                usage: Default::default(),
            })
            .unwrap();
        assert_eq!(
            title_in(&at(path.clone()), "ses_a").unwrap().as_deref(),
            Some("Täst")
        );
        let e = title_in(&at(path), "ses_b").unwrap_err().to_string();
        assert_eq!(e, "there's no session ses_b");
    }
}
