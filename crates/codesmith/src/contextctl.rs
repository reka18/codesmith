//! `codesmith context`: the context stores on this machine, their
//! sessions, a session's preview, and importing one into a CodeSmith
//! session (see `docs/sessions.md#importing-context` and
//! `docs/design/context-import.md`).
//!
//! Reading another tool's store asks first, as any read outside the
//! project does: on the terminal, or, with none, only a configured allow
//! rule lets it, and otherwise it is refused naming the rule to add.

use anyhow::{anyhow, Context, Result};
use codesmith_core::context::{self, normal, ContextStore, Env, Limits, Mode, Place};
use codesmith_core::permission::{Asker, Gate, Reply, Request};
use codesmith_core::store::{self, Info, Record};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(clap::Subcommand)]
pub enum ContextCmd {
    /// Each context store: whether it is on this machine, where it looked,
    /// and how many sessions it holds.
    Stores {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// List a store's sessions: this folder's first, newest first.
    List {
        /// Only this store (see `context stores`).
        #[arg(long)]
        store: Option<String>,
        /// Sessions of every folder, not only this project's.
        #[arg(long)]
        all: bool,
        /// Only sessions whose title or folder contains this.
        #[arg(long)]
        search: Option<String>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Preview a session, redacted: what it holds and what each mode
    /// would import.
    Show {
        /// STORE:SESSION (a session id, a unique prefix, or `latest`).
        spec: Option<String>,
        /// A `codesmith session export` file instead.
        #[arg(long, conflicts_with = "spec")]
        file: Option<PathBuf>,
        /// The turns last-N mode would take.
        #[arg(long)]
        turns: Option<usize>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Import a session's conversation into a new session in this folder,
    /// or into `--session`.
    Import {
        /// STORE:SESSION (a session id, a unique prefix, or `latest`).
        spec: Option<String>,
        /// A `codesmith session export` file instead.
        #[arg(long, conflicts_with = "spec")]
        file: Option<PathBuf>,
        /// `last` (the last N turns, the default for now) or `full`
        /// (every turn, when it fits). `summary` comes in a later release.
        #[arg(long)]
        mode: Option<String>,
        /// The turns `--mode last` takes (default 10).
        #[arg(long)]
        turns: Option<usize>,
        /// Add it to this session instead of a new one.
        #[arg(long)]
        session: Option<String>,
        /// Print exactly what would be imported; write nothing.
        #[arg(long)]
        dry_run: bool,
    },
}

/// Answers when there is no terminal to ask on: refuses, naming the rule
/// that would allow the request.
struct NoTerminal;

impl Asker for NoTerminal {
    fn ask(&self, req: &Request) -> Reply {
        Reply::Reject(Some(no_terminal(req)))
    }
}

/// What a refused request without a terminal says.
pub(crate) fn no_terminal(req: &Request) -> String {
    let resource = req.save.first().or(req.resources.first());
    format!(
        "there is no terminal to ask on; to allow it, add {{\"action\": \"{}\", \"resource\": \"{}\", \"effect\": \"allow\"}} to \"permissions\" in your config",
        req.action,
        resource.map(String::as_str).unwrap_or("*")
    )
}

/// The permission gate the commands read stores through: the default
/// agent's rules (built-in, configured, secret guards) and the project's
/// saved approvals, asking on the terminal when there is one.
fn gate(loaded: Option<&codesmith_core::config::Loaded>, cwd: &Path) -> Gate {
    let rules = loaded
        .and_then(|l| {
            let agent = l
                .config
                .default_agent
                .clone()
                .unwrap_or_else(|| "build".into());
            codesmith_core::agent::resolve(&l.config, &agent)
                .or_else(|| codesmith_core::agent::resolve(&l.config, "build"))
        })
        .map(|a| a.permissions)
        .unwrap_or_else(codesmith_core::permission::base_rules);
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .is_ok();
    let asker: Arc<dyn Asker> = if tty {
        Arc::new(crate::cli::Terminal)
    } else {
        Arc::new(NoTerminal)
    };
    let mut g = Gate::new(rules, asker);
    if let Some(book) = crate::cli::open_store()
        .ok()
        .and_then(|s| s.path())
        .and_then(|p| codesmith_core::approvals::Book::open(&p).ok())
    {
        let root = loaded
            .map(|l| l.root.clone())
            .unwrap_or_else(|| codesmith_core::config::project_root(cwd));
        g.set_durable(
            Arc::new(book),
            codesmith_core::approvals::project_key(&root),
        );
    }
    g
}

pub fn run(cwd: PathBuf, what: ContextCmd) -> Result<()> {
    let env = Env::from_process();
    let limits = Limits::default();
    match what {
        ContextCmd::Stores { json } => stores(&cwd, &env, &limits, json),
        ContextCmd::List {
            store,
            all,
            search,
            json,
        } => list(&cwd, &env, &limits, store, all, search, json),
        ContextCmd::Show {
            spec,
            file,
            turns,
            json,
        } => show(&cwd, &env, &limits, spec, file, turns, json),
        ContextCmd::Import {
            spec,
            file,
            mode,
            turns,
            session,
            dry_run,
        } => {
            let mode = Mode::parse(mode.as_deref(), turns)?;
            if mode == Mode::Summary {
                return Err(anyhow!(normal::SUMMARY_NOT_BUILT));
            }
            import(&cwd, &env, &limits, spec, file, mode, session, dry_run)
        }
    }
}

fn stores(cwd: &Path, env: &Env, limits: &Limits, json: bool) -> Result<()> {
    let root = codesmith_core::config::project_root(cwd);
    let loaded = Some(codesmith_core::config::load(cwd)?);
    let gate = gate(loaded.as_ref(), cwd);
    let mut rows = Vec::new();
    for s in context::stores() {
        let looked = s.roots(env);
        let found = context::found_roots(s.as_ref(), env);
        // Counting reads the store: only where no ask is needed.
        let asks = found.iter().any(|r| {
            context::asks(s.as_ref(), r, &root, &env.home)
                && !gate.allows(
                    "external_directory",
                    &context::read_request(s.as_ref(), r, &env.home).resources,
                )
        });
        let (sessions, here, error) = if found.is_empty() || asks {
            (0, 0, None)
        } else {
            match context::list_granted(s.as_ref(), &found, limits, &gate) {
                Ok(list) => {
                    let here = list
                        .iter()
                        .filter(|x| {
                            context::place(x.cwd.as_deref(), &root, &env.home) != Place::Other
                        })
                        .count();
                    (list.len(), here, None)
                }
                Err(e) => (0, 0, Some(format!("{e:#}"))),
            }
        };
        rows.push(serde_json::json!({
            "id": s.id(),
            "name": s.name(),
            "found": !found.is_empty(),
            "asks": asks,
            "looked": looked,
            "sessions": sessions,
            "here": here,
            "error": error,
        }));
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    for r in rows {
        let looked: Vec<String> = r["looked"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str())
            .map(|p| normal::tilde(Path::new(p), &env.home))
            .collect();
        let state = if let Some(e) = r["error"].as_str() {
            format!("unreadable: {e}")
        } else if r["asks"] == true {
            "found; not counted, since reading it asks first (`context list` asks)".into()
        } else if r["found"] == true {
            format!("{} sessions, {} for this folder", r["sessions"], r["here"])
        } else {
            "not found".into()
        };
        println!(
            "{:<12} {:<12} {state}\n             looked in {}",
            r["id"].as_str().unwrap_or(""),
            r["name"].as_str().unwrap_or(""),
            looked.join(", ")
        );
    }
    Ok(())
}

fn chosen_stores(store: Option<&str>) -> Result<Vec<Box<dyn ContextStore>>> {
    match store {
        Some(id) => Ok(vec![context::store(id).ok_or_else(|| {
            anyhow!("no context store {id:?} (see `codesmith context stores`)")
        })?]),
        None => Ok(context::stores()),
    }
}

#[allow(clippy::too_many_arguments)]
fn list(
    cwd: &Path,
    env: &Env,
    limits: &Limits,
    store: Option<String>,
    all: bool,
    search: Option<String>,
    json: bool,
) -> Result<()> {
    let root = codesmith_core::config::project_root(cwd);
    let loaded = Some(codesmith_core::config::load(cwd)?);
    let gate = gate(loaded.as_ref(), cwd);
    let mut rows = Vec::new();
    for s in chosen_stores(store.as_deref())? {
        if context::found_roots(s.as_ref(), env).is_empty() {
            continue;
        }
        let roots = context::grant(s.as_ref(), env, &root, &gate)?;
        let sessions = context::list_granted(s.as_ref(), &roots, limits, &gate)?;
        for (place, r) in context::ordered(sessions, &root, &env.home) {
            if !all && place == Place::Other {
                continue;
            }
            if search.as_deref().is_some_and(|q| !context::matches(&r, q)) {
                continue;
            }
            rows.push((place, r));
        }
    }
    if json {
        let v: Vec<serde_json::Value> = rows
            .iter()
            .map(|(p, r)| {
                let mut v = json_ref(r);
                v["place"] = serde_json::to_value(p).unwrap_or_default();
                v
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    if rows.is_empty() {
        println!(
            "No sessions{}.",
            if all {
                ""
            } else {
                " for this folder (use --all for every folder)"
            }
        );
    }
    for (_, r) in rows {
        let title = r
            .title
            .as_deref()
            .map(one_line)
            .unwrap_or("(untitled)".into());
        let folder = r
            .cwd
            .as_deref()
            .map(|c| context::shown_folder(c, &env.home))
            .unwrap_or_default();
        println!(
            "{}:{}  {}  {title}  \x1b[2m{folder}\x1b[0m",
            r.store,
            r.id,
            when(r.updated)
        );
    }
    Ok(())
}

/// The session `spec` or `file` names, read.
fn read(
    cwd: &Path,
    env: &Env,
    limits: &Limits,
    spec: Option<String>,
    file: Option<PathBuf>,
) -> Result<(Box<dyn ContextStore>, context::Transcript)> {
    if let Some(file) = file {
        // A file you name on the command line is yours to read.
        let file = cwd.join(file);
        let store = context::store(context::codesmith::ID).expect("built in");
        let s = store
            .list(&file, limits)?
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("{} holds no session", file.display()))?;
        let t = store.read(&s, limits)?;
        return Ok((store, t));
    }
    let spec = spec.ok_or_else(|| {
        anyhow!("name a session as STORE:SESSION (see `codesmith context list`), or give --file")
    })?;
    let (store, session) = context::parse_spec(&spec)?;
    if context::found_roots(store.as_ref(), env).is_empty() {
        return Err(anyhow!(
            "{} isn't on this machine (see `codesmith context stores`)",
            store.name()
        ));
    }
    let root = codesmith_core::config::project_root(cwd);
    // A config that doesn't load is an error, never the built-in rules
    // alone: they'd drop every `read` deny you configured.
    let gate = gate(Some(&codesmith_core::config::load(cwd)?), cwd);
    let roots = context::grant(store.as_ref(), env, &root, &gate)?;
    let sessions = context::ordered(
        context::list_granted(store.as_ref(), &roots, limits, &gate)?,
        &root,
        &env.home,
    );
    let s = context::pick(&sessions, &session)?;
    let t = context::read_granted(store.as_ref(), &s, limits, &gate)?;
    Ok((store, t))
}

/// The tokens an import may use: the configured share of `model`'s
/// context window (or of the unknown-window default).
fn budget(
    loaded: Option<&codesmith_core::config::Loaded>,
    model: Option<&str>,
    limits: &Limits,
) -> u64 {
    let window = loaded
        .zip(model)
        .and_then(|(l, m)| l.config.resolve_model(m).ok())
        .and_then(|m| m.context);
    context::budget(window, limits)
}

fn secrets(loaded: Option<&codesmith_core::config::Loaded>) -> Vec<String> {
    loaded
        .map(|l| codesmith_core::export::known_secrets(&l.config))
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn show(
    cwd: &Path,
    env: &Env,
    limits: &Limits,
    spec: Option<String>,
    file: Option<PathBuf>,
    turns: Option<usize>,
    json: bool,
) -> Result<()> {
    let loaded = Some(codesmith_core::config::load(cwd)?);
    let (store, t) = read(cwd, env, limits, spec, file)?;
    let n = normal::normalise(&t, store.name(), &secrets(loaded.as_ref()), &env.home);
    let model = loaded.as_ref().and_then(|l| l.config.default_model());
    let budget = budget(loaded.as_ref(), model.as_deref(), limits);
    let last = turns.unwrap_or(normal::DEFAULT_TURNS);
    let p = normal::preview(&n, last, budget);
    if json {
        let v = serde_json::json!({"session": json_ref(&n.session), "title": n.title, "folder": n.folder, "preview": p});
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    let s = &n.session;
    println!("{} session {}", store.name(), s.id);
    println!("  title     {}", n.title.as_deref().unwrap_or("(untitled)"));
    if let Some(f) = &n.folder {
        println!("  folder    {f}");
    }
    if let Some(c) = s.created {
        println!("  created   {}", when(c));
    }
    println!("  updated   {}", when(s.updated));
    let before = if p.has_summary {
        format!(", after its own summary of {} earlier", p.before_summary)
    } else {
        String::new()
    };
    println!("  turns     {}{before}", p.turns);
    println!("  size      {} KiB", s.bytes.div_ceil(1024));
    println!("  redacted  {}", p.redactions.describe());
    if !p.skipped.is_empty() {
        let skipped: Vec<String> = p.skipped.iter().map(|(k, v)| format!("{v} {k}")).collect();
        println!("  skipped   {}", skipped.join(", "));
    }
    if let Some(f) = &p.first_prompt {
        println!("\nFirst prompt:\n{}", indent(f));
    }
    if let Some(l) = &p.last_reply {
        println!("\nLast reply:\n{}", indent(l));
    }
    println!(
        "\nModes (an import may use {} tokens, half the model's context window):",
        p.budget
    );
    let fit = |f: &normal::Fit| {
        if f.fits {
            format!("{} turns, about {} tokens", f.turns, f.tokens)
        } else {
            format!("about {} tokens: doesn't fit", f.tokens)
        }
    };
    println!("  --mode last --turns {last:<4} {}", fit(&p.last));
    println!("  --mode full             {}", fit(&p.full));
    println!("  --mode summary          not built yet");
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn import(
    cwd: &Path,
    env: &Env,
    limits: &Limits,
    spec: Option<String>,
    file: Option<PathBuf>,
    mode: Mode,
    session: Option<String>,
    dry_run: bool,
) -> Result<()> {
    let loaded = Some(codesmith_core::config::load(cwd)?);
    let db = crate::cli::open_store()?;
    let target = match &session {
        Some(id) => Some(db.get(id)?.ok_or_else(|| anyhow!("no session {id}"))?),
        None => None,
    };
    let model = match &target {
        Some(info) => Some(info.model.clone()).filter(|m| !m.is_empty()),
        None => loaded.as_ref().and_then(|l| l.config.default_model()),
    };
    let budget = budget(loaded.as_ref(), model.as_deref(), limits);
    let (store, t) = read(cwd, env, limits, spec, file)?;
    let n = normal::normalise(&t, store.name(), &secrets(loaded.as_ref()), &env.home);
    let built = normal::build(&n, mode, budget)?;
    if dry_run {
        println!("{}", built.text);
        eprintln!("{}", summary_line(&n, &built, None));
        return Ok(());
    }
    let record = normal::record(&n, &built);
    let (id, root) = match target {
        Some(info) => {
            let root = codesmith_core::config::project_root(Path::new(&info.directory));
            (info.id, root)
        }
        None => {
            let id = codesmith_core::session::new_id();
            let t = store::now();
            let config = loaded.as_ref().map(|l| &l.config);
            db.create(&Info {
                id: id.clone(),
                directory: cwd.display().to_string(),
                title: n.title.as_ref().map(|t| format!("{t} (imported)")),
                agent: config
                    .and_then(|c| c.default_agent.clone())
                    .unwrap_or_else(|| "build".into()),
                model: model.clone().unwrap_or_default(),
                parent_id: None,
                created: t,
                updated: t,
                usage: Default::default(),
            })
            .context("creating the session")?;
            (id, codesmith_core::config::project_root(cwd))
        }
    };
    // A turn snapshot first, so `session undo` removes the import alone.
    let snapshots = loaded
        .as_ref()
        .and_then(|l| l.config.snapshots)
        .unwrap_or(true);
    if snapshots {
        if let Some(snaps) = codesmith_core::snapshot::Snapshots::for_project(&root) {
            if let Ok(tree) = snaps.capture() {
                db.append(&id, &Record::Snapshot { tree })?;
            }
        }
    }
    db.append(&id, &record)?;
    println!("{}", summary_line(&n, &built, Some(&id)));
    if session.is_none() {
        println!(
            "Continue it with `codesmith --session {id}` or `codesmith run --session {id} \"…\"`."
        );
    }
    Ok(())
}

fn summary_line(n: &normal::Normalised, b: &normal::Built, into: Option<&str>) -> String {
    let what = match b.mode {
        Mode::Full => format!("all {} turns", b.total),
        _ => format!("the last {} of {} turns", b.used, b.total),
    };
    let dropped = if b.dropped > 0 {
        format!(
            " ({} older turns left out to fit half the model's context window)",
            b.dropped
        )
    } else {
        String::new()
    };
    let redacted = match b.redactions.total() {
        0 => String::new(),
        _ => format!("; redacted {}", b.redactions.describe()),
    };
    let verb = if into.is_some() {
        "Imported"
    } else {
        "Would import"
    };
    let into = match into {
        Some(id) => format!(" into session {id}"),
        None => " (dry run: nothing written)".into(),
    };
    format!(
        "{verb} {what} of {} session {}{into}, about {} tokens{dropped}{redacted}.",
        n.store_name, n.session.id, b.tokens
    )
}

/// A session as JSON, its folder as shown (printable), not as recorded.
fn json_ref(r: &context::SessionRef) -> serde_json::Value {
    let mut v = serde_json::to_value(r).unwrap_or_default();
    if let Some(c) = &r.cwd {
        v["cwd"] = serde_json::Value::String(context::printable(&c.to_string_lossy(), &[]));
    }
    v
}

fn one_line(s: &str) -> String {
    context::shown_title(s, &[])
}

fn indent(s: &str) -> String {
    s.lines()
        .map(|l| format!("  {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn when(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| ms.to_string())
}
