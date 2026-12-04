//! `telchar __agent NAME` (D101): what a headless agent's login service
//! runs. It reads the agent's `agent.json`, makes its environment the
//! agent's ([`telchar_core::agents::launch`]: its own `HOME`, `GNUPGHOME`
//! when it has a key, the saved `PATH`, no `TAILBUS_AGENT`), starts its
//! `gpg-agent` when it has a key, goes to its working folder, and runs
//! `telchar --headless --name NAME` there ([`crate::headless::run`],
//! called with the agent's name and its model, agent, read-only and asks
//! settings, not through argv).
//!
//! The agent's settings were applied when its answers were saved (its own
//! config, `AGENTS.md` and git config are generated then), so nothing here
//! writes to its folder.
//!
//! The environment is set before any thread starts ([`prepare`], from
//! `main`), so it's this process's own; then [`run`] serves.

use telchar_core::agents::{self, Launch};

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

/// Run the agent's headless session until SIGTERM: the exit code.
pub async fn run(l: Launch) -> i32 {
    telchar_core::providers::claude_agent::use_saved_token();
    // A broker it starts keeps the user's mailbox, not one in its HOME.
    let state_home = agents::user_state_dir()
        .parent()
        .map(std::path::Path::to_path_buf);
    let opts = crate::headless::Opts {
        name: l.name.clone(),
        session: None,
        model: l.model.clone(),
        agent: l.agent.clone(),
        // The folder was chosen in the wizard; nobody is here to confirm.
        any_folder: true,
        auto: l.auto,
        state_home,
    };
    // `prepare` went to the folder; its read-only setting is set already.
    let cwd = match l.cwd.canonicalize() {
        Ok(c) => c,
        Err(e) => {
            log(format!("{}: {e}", l.cwd.display()));
            return 1;
        }
    };
    match crate::headless::run(cwd, opts).await {
        Ok(()) => 0,
        Err(e) => {
            log(format!("{e:#}"));
            1
        }
    }
}
