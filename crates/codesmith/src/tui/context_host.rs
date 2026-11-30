//! `/context-import`: another session's conversation brought into this
//! one (see `docs/design/context-import.md`, decision D40). Pick a store,
//! then a session (this folder's first, searchable by title and folder),
//! see its preview, and choose a mode; or give it all at once as
//! `/context-import STORE:SESSION [--mode last|full] [--turns N]`.
//!
//! Reading another tool's store asks first, through the session's own
//! permission gate (the ask is the usual permission dialog, and "always"
//! saves it for this project), before anything in the store is opened.
//! The reading runs on a blocking thread; the UI goes on drawing and
//! answers the ask. The import always goes into the current session.

use super::app::{Modal, Pick, PickItem, Picker};
use super::bridge::Ev;
use super::Runner;
use anyhow::{anyhow, Result};
use codesmith_core::context::{self, normal, Env, Limits, Mode, Place, SessionRef};
use codesmith_core::permission::Gate;
use std::path::PathBuf;

/// The modes the picker offers, in order. Summary mode joins the front of
/// this list when it is built (decision 3 of the design makes it the
/// default).
pub(super) const MODES: &[&str] = &["last", "full"];

/// What a background read sent back.
pub enum Loaded {
    /// A store's sessions, ordered for this project.
    Sessions {
        seq: u64,
        store: &'static str,
        result: std::result::Result<Vec<(Place, SessionRef)>, String>,
    },
    /// One session read, normalised and redacted, with its preview.
    Preview {
        seq: u64,
        result: std::result::Result<Box<Prepared>, String>,
        /// Import at once in this mode (the command named one).
        then: Option<Mode>,
    },
}

/// A session read and ready to import.
#[derive(Debug)]
pub struct Prepared {
    pub n: normal::Normalised,
    pub preview: normal::Preview,
    pub budget: u64,
    pub turns: usize,
}

/// The import in progress: which session it is for, and what was read.
#[derive(Default)]
pub(super) struct Flow {
    /// Bumped by every step started, so a late answer of an abandoned one
    /// is dropped.
    seq: u64,
    /// The session the import goes into.
    session: String,
    /// The store whose sessions the picker lists, and those sessions, as
    /// listed once its read was granted (picking one doesn't ask again).
    store: Option<&'static str>,
    sessions: Vec<SessionRef>,
    prepared: Option<Box<Prepared>>,
    turns: usize,
}

impl Flow {
    /// A new import into `session`: whatever an earlier one read is gone,
    /// and its late answers are dropped.
    fn start(&mut self, session: &str, turns: usize) {
        *self = Flow {
            seq: self.seq + 1,
            session: session.to_string(),
            turns,
            ..Flow::default()
        };
    }

    /// A step started: its number, which only its own answer carries.
    fn step(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// Whether an answer numbered `seq` is for the latest step.
    fn current(&self, seq: u64) -> bool {
        seq == self.seq
    }

    /// What was read, to import into `session` now: nothing when nothing
    /// was read; an error when the session shown changed since, or when
    /// it isn't `idle` (a turn holds it). Either way it is read again.
    fn take_for(&mut self, session: &str, idle: bool) -> Result<Option<Box<Prepared>>> {
        let Some(p) = self.prepared.take() else {
            return Ok(None);
        };
        if self.session != session {
            return Err(anyhow!(
                "the session changed since the import started; run /context-import again"
            ));
        }
        if !idle {
            return Err(anyhow!(
                "wait for the current turn to finish, then run /context-import again"
            ));
        }
        Ok(Some(p))
    }
}

/// `/context-import`'s arguments: `STORE:SESSION`, `--mode`, `--turns`.
#[derive(Debug, PartialEq)]
pub(super) struct Args {
    pub spec: Option<String>,
    pub mode: Option<Mode>,
    pub turns: Option<usize>,
}

pub(super) fn parse_args(args: &str) -> Result<Args> {
    let mut spec = None;
    let mut mode = None;
    let mut turns = None;
    let mut words = args.split_whitespace();
    while let Some(w) = words.next() {
        let (flag, inline) = match w.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (w, None),
        };
        let mut value = |name: &str| {
            inline
                .clone()
                .or_else(|| words.next().map(str::to_string))
                .ok_or_else(|| anyhow!("{name} needs a value"))
        };
        match flag {
            "--mode" => mode = Some(value("--mode")?),
            "--turns" => {
                let v = value("--turns")?;
                turns = Some(
                    v.parse::<usize>()
                        .map_err(|_| anyhow!("--turns takes a number, not {v}"))?,
                );
            }
            f if f.starts_with('-') => {
                return Err(anyhow!(
                    "/context-import takes STORE:SESSION, --mode last|full and --turns N, not {f}"
                ))
            }
            _ if spec.is_some() => {
                return Err(anyhow!("/context-import takes one STORE:SESSION, not {w}"))
            }
            _ => spec = Some(w.to_string()),
        }
    }
    let mode = if mode.is_some() || turns.is_some() {
        let m = Mode::parse(mode.as_deref(), turns)?;
        if m == Mode::Summary {
            return Err(anyhow!(normal::SUMMARY_NOT_BUILT));
        }
        Some(m)
    } else {
        None
    };
    if spec.is_none() && mode.is_some() {
        return Err(anyhow!(
            "name the session too: /context-import STORE:SESSION --mode …"
        ));
    }
    Ok(Args { spec, mode, turns })
}

/// `s` on one line, redacted and without control or format characters
/// (escapes, bidi overrides, zero-width characters), at most `max`
/// characters.
fn one_line(s: &str, max: usize) -> String {
    let flat = context::shown_title(&s.replace(char::is_control, " "), &[]);
    if flat.chars().count() > max {
        let mut t: String = flat.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    } else {
        flat
    }
}

/// A size in KiB or MiB.
fn size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} KiB", bytes.div_ceil(1024))
    }
}

/// The session picker's rows: this folder's sessions, then the rest.
pub(super) fn session_items(
    sessions: &[(Place, SessionRef)],
    current: &str,
    home: &std::path::Path,
) -> Vec<PickItem> {
    sessions
        .iter()
        // Importing a session into itself is never what's meant.
        .filter(|(_, s)| !(s.store == context::codesmith::ID && s.id == current))
        .map(|(place, s)| {
            let folder = s
                .cwd
                .as_deref()
                .map(|c| normal::tilde(c, home))
                .unwrap_or_else(|| "(no folder)".into());
            let here = match place {
                Place::Root => "here",
                Place::Under => "below here",
                Place::Other => "elsewhere",
            };
            PickItem {
                id: s.id.clone(),
                label: one_line(s.title.as_deref().unwrap_or("(untitled)"), 60),
                detail: format!(
                    "{} · {} · {} · {here}",
                    super::ago(s.updated),
                    size(s.bytes),
                    one_line(&folder, 50)
                ),
                current: false,
            }
        })
        .collect()
}

/// The preview under the mode picker: what the session holds, redacted.
pub(super) fn preview_note(p: &Prepared, store_name: &str) -> String {
    let pv = &p.preview;
    let mut out = Vec::new();
    let mut facts = vec![format!("{store_name} session {}", p.n.session.id)];
    if let Some(f) = &p.n.folder {
        facts.push(one_line(f, 50));
    }
    facts.push(format!("updated {}", super::ago(p.n.session.updated)));
    facts.push(size(p.n.session.bytes));
    out.push(facts.join(" · "));
    let before = if pv.has_summary {
        format!(
            ", after {store_name}'s own summary of {} earlier",
            pv.before_summary
        )
    } else {
        String::new()
    };
    out.push(format!(
        "{} turns{before} · redacted {}",
        pv.turns,
        pv.redactions.describe()
    ));
    if !pv.skipped.is_empty() {
        let s: Vec<String> = pv.skipped.iter().map(|(k, v)| format!("{v} {k}")).collect();
        out.push(format!("skipped {}", s.join(", ")));
    }
    if let Some(f) = &pv.first_prompt {
        out.push(format!("First prompt: {}", one_line(f, 90)));
    }
    if let Some(l) = &pv.last_reply {
        out.push(format!("Last reply: {}", one_line(l, 90)));
    }
    out.push(format!(
        "An import may use {} tokens (half the model's context window). It is added to this session as data, not as your message.",
        pv.budget
    ));
    out.join("\n")
}

/// The mode picker's rows: the modes that fit.
pub(super) fn mode_items(p: &Prepared) -> Vec<PickItem> {
    let pv = &p.preview;
    MODES
        .iter()
        .filter_map(|m| match *m {
            "last" => Some(PickItem {
                id: "last".into(),
                label: format!("Last {} turns", p.turns),
                detail: if pv.last.fits {
                    let kept = if pv.last.turns < p.turns.min(pv.turns) {
                        " (older ones left out to fit)".to_string()
                    } else {
                        String::new()
                    };
                    format!(
                        "{} turns{kept}, about {} tokens",
                        pv.last.turns, pv.last.tokens
                    )
                } else {
                    format!("about {} tokens: doesn't fit", pv.last.tokens)
                },
                current: true,
            }),
            // Full is offered only when it fits.
            "full" if pv.full.fits => Some(PickItem {
                id: "full".into(),
                label: "Full conversation".into(),
                detail: format!(
                    "all {} turns, about {} tokens",
                    pv.full.turns, pv.full.tokens
                ),
                current: false,
            }),
            _ => None,
        })
        .collect()
}

/// The mode a picked row stands for.
fn mode_of(id: &str, turns: usize) -> Option<Mode> {
    match id {
        "last" => Some(Mode::Last(turns)),
        "full" => Some(Mode::Full),
        _ => None,
    }
}

/// The session `store` holds, read through `gate` (asking first, and
/// reading nothing when refused), normalised and previewed.
#[allow(clippy::too_many_arguments)]
fn prepare(
    store: &dyn context::ContextStore,
    s: &SessionRef,
    gate: &Gate,
    env: &Env,
    limits: &Limits,
    secrets: &[String],
    budget: u64,
    turns: usize,
) -> Result<Box<Prepared>> {
    let t = context::read_granted(store, s, limits, gate)?;
    let n = normal::normalise(&t, store.name(), secrets, &env.home);
    let preview = normal::preview(&n, turns, budget);
    Ok(Box::new(Prepared {
        n,
        preview,
        budget,
        turns,
    }))
}

impl Runner {
    /// `/context-import [STORE:SESSION] [--mode M] [--turns N]`.
    pub(super) fn context_import(&mut self, args: &str) -> Result<()> {
        let args = parse_args(args)?;
        let Some(s) = &self.session else {
            return Ok(());
        };
        self.context_flow
            .start(&s.id, args.turns.unwrap_or(normal::DEFAULT_TURNS));
        if let Some(spec) = args.spec {
            return self.context_read_named(&spec, args.mode);
        }
        let env = Env::from_process();
        let items: Vec<PickItem> = context::stores()
            .iter()
            .filter_map(|st| {
                let roots = context::found_roots(st.as_ref(), &env);
                let first = roots.first()?;
                let root = codesmith_core::config::project_root(&s.cwd);
                let asks = roots
                    .iter()
                    .any(|r| context::asks(st.as_ref(), r, &root, &env.home));
                Some(PickItem {
                    id: st.id().to_string(),
                    label: st.name().to_string(),
                    detail: if asks {
                        format!("{} · asks before reading", normal::tilde(first, &env.home))
                    } else {
                        "this CodeSmith's sessions".into()
                    },
                    current: false,
                })
            })
            .collect();
        if items.is_empty() {
            self.app.notice(
                "No context stores found on this machine (`codesmith context stores` says where it looked).",
            );
            return Ok(());
        }
        let mut p = Picker::new(Pick::ContextStore, "Import context from", items);
        p.footer = Some(
            "Brings another session's conversation into this one, as data for the model.".into(),
        );
        self.app.modal = Some(Modal::Picker(p));
        Ok(())
    }

    /// The gate, budget and secrets a read for the current session uses.
    fn context_inputs(&self) -> Option<(Gate, u64, Vec<String>, PathBuf)> {
        let s = self.session.as_ref()?;
        let budget = context::budget(s.model.context, &Limits::default());
        let secrets = codesmith_core::export::known_secrets(&self.loaded.config);
        let root = codesmith_core::config::project_root(&s.cwd);
        Some((s.gate_for_bus(), budget, secrets, root))
    }

    /// A store was picked: ask to read it, then list its sessions, on a
    /// blocking thread.
    pub(super) fn context_store_picked(&mut self, id: &str) -> Result<()> {
        let Some(store) = context::store(id) else {
            return Err(anyhow!("no context store {id}"));
        };
        let Some((gate, _, _, root)) = self.context_inputs() else {
            return Ok(());
        };
        let seq = self.context_flow.step();
        self.context_flow.store = Some(store.id());
        let mut p = Picker::new(
            Pick::ContextSession,
            &format!("{} sessions", store.name()),
            vec![],
        );
        p.empty = Some(format!("Reading {}'s sessions…", store.name()));
        self.app.modal = Some(Modal::Picker(p));
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let env = Env::from_process();
            let limits = Limits::default();
            let result = context::grant(store.as_ref(), &env, &root, &gate)
                .and_then(|roots| context::list_granted(store.as_ref(), &roots, &limits, &gate))
                .map(|list| context::ordered(list, &root, &env.home))
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Ev::Context(Box::new(Loaded::Sessions {
                seq,
                store: store.id(),
                result,
            })));
        });
        Ok(())
    }

    /// `/context-import STORE:SESSION …`: read it, then import in `mode`
    /// or show the mode picker.
    fn context_read_named(&mut self, spec: &str, mode: Option<Mode>) -> Result<()> {
        let (store, session) = context::parse_spec(spec)?;
        let Some((gate, budget, secrets, root)) = self.context_inputs() else {
            return Ok(());
        };
        let seq = self.context_flow.seq;
        let turns = self.context_flow.turns;
        let current = self.session_id.clone();
        self.app.notice(format!("Reading {}…", store.name()));
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let env = Env::from_process();
            let limits = Limits::default();
            let result = (|| {
                if context::found_roots(store.as_ref(), &env).is_empty() {
                    return Err(anyhow!(
                        "{} isn't on this machine (see `codesmith context stores`)",
                        store.name()
                    ));
                }
                let roots = context::grant(store.as_ref(), &env, &root, &gate)?;
                let list = context::list_granted(store.as_ref(), &roots, &limits, &gate)?;
                let mut sessions = context::ordered(list, &root, &env.home);
                // `latest` never means the session importing.
                sessions.retain(|(_, s)| !(s.store == context::codesmith::ID && s.id == current));
                let s = context::pick(&sessions, &session)?;
                prepare(
                    store.as_ref(),
                    &s,
                    &gate,
                    &env,
                    &limits,
                    &secrets,
                    budget,
                    turns,
                )
            })()
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Ev::Context(Box::new(Loaded::Preview {
                seq,
                result,
                then: mode,
            })));
        });
        Ok(())
    }

    /// A session was picked: read it on a blocking thread. Its store's
    /// read was granted when it was listed; only a `read` rule on the file
    /// itself is checked (and may ask) now.
    pub(super) fn context_session_picked(&mut self, id: &str) -> Result<()> {
        let Some(store) = self.context_flow.store.and_then(context::store) else {
            return Ok(());
        };
        let Some(s) = self
            .context_flow
            .sessions
            .iter()
            .find(|s| s.id == id)
            .cloned()
        else {
            return Err(anyhow!("no session {id} in that store"));
        };
        let Some((gate, budget, secrets, _)) = self.context_inputs() else {
            return Ok(());
        };
        let seq = self.context_flow.step();
        let turns = self.context_flow.turns;
        let mut p = Picker::new(
            Pick::ContextMode,
            &format!("Reading {}", store.name()),
            vec![],
        );
        p.empty = Some(format!("Reading the {} session…", store.name()));
        p.filterable = false;
        self.app.modal = Some(Modal::Picker(p));
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let env = Env::from_process();
            let limits = Limits::default();
            let result = prepare(
                store.as_ref(),
                &s,
                &gate,
                &env,
                &limits,
                &secrets,
                budget,
                turns,
            )
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Ev::Context(Box::new(Loaded::Preview {
                seq,
                result,
                then: None,
            })));
        });
        Ok(())
    }

    /// A background read finished.
    pub(super) fn on_context(&mut self, l: Loaded) {
        match l {
            Loaded::Sessions { seq, store, result } => {
                if !self.context_flow.current(seq) {
                    return;
                }
                let name = context::store_name(store);
                match result {
                    Err(e) => {
                        self.close_context_picker();
                        self.app.error(format!("Couldn't read {name}: {e}"));
                    }
                    Ok(list) => {
                        let home = Env::from_process().home;
                        let items = session_items(&list, &self.session_id, &home);
                        self.context_flow.sessions = list.into_iter().map(|(_, s)| s).collect();
                        let mut p =
                            Picker::new(Pick::ContextSession, &format!("{name} sessions"), items);
                        p.empty = Some(format!("No {name} sessions found."));
                        p.footer = Some(
                            "This folder's sessions first; type to search titles and folders."
                                .into(),
                        );
                        self.app.modal = Some(Modal::Picker(p));
                    }
                }
            }
            Loaded::Preview { seq, result, then } => {
                if !self.context_flow.current(seq) {
                    return;
                }
                let p = match result {
                    Err(e) => {
                        self.close_context_picker();
                        self.app.error(format!("Couldn't import: {e}"));
                        return;
                    }
                    Ok(p) => p,
                };
                if let Some(mode) = then {
                    self.context_flow.prepared = Some(p);
                    if let Err(e) = self.context_finish(mode) {
                        self.app.error(format!("Couldn't import: {e:#}"));
                    }
                    return;
                }
                let name = p.n.store_name.clone();
                let items = mode_items(&p);
                let title = format!(
                    "Import “{}”",
                    one_line(p.n.title.as_deref().unwrap_or("(untitled)"), 50)
                );
                let mut picker = Picker::new(Pick::ContextMode, &title, items);
                picker.filterable = false;
                picker.empty = Some("Nothing to import: the session holds no turns.".into());
                picker.footer = Some(preview_note(&p, &name));
                self.context_flow.prepared = Some(p);
                self.app.modal = Some(Modal::Picker(picker));
            }
        }
    }

    /// A mode was picked.
    pub(super) fn context_mode_picked(&mut self, id: &str) -> Result<()> {
        let mode = mode_of(id, self.context_flow.turns).ok_or_else(|| anyhow!("no mode {id}"))?;
        self.context_finish(mode)
    }

    /// Add the prepared session to the current one, in `mode`.
    fn context_finish(&mut self, mode: Mode) -> Result<()> {
        let idle = self.session.is_some() && !self.app.busy;
        let Some(p) = self.context_flow.take_for(&self.session_id, idle)? else {
            return Ok(());
        };
        let Some(s) = self.session.as_mut() else {
            return Ok(());
        };
        let built = normal::build(&p.n, mode, p.budget)?;
        let record = normal::record(&p.n, &built);
        let codesmith_core::store::Record::Import { text, media, .. } = &record else {
            return Err(anyhow!("not an import record"));
        };
        let message = codesmith_core::store::import_message(text, media);
        s.import_context(record.clone())?;
        self.app
            .entries
            .extend(super::app::replay(std::slice::from_ref(&message)));
        let what = match built.mode {
            Mode::Full => format!("all {} turns", built.total),
            _ => format!("the last {} of {} turns", built.used, built.total),
        };
        let dropped = if built.dropped > 0 {
            format!(" ({} older turns left out to fit)", built.dropped)
        } else {
            String::new()
        };
        self.app.notice(format!(
            "Imported {what} of {} session {}, about {} tokens{dropped}. It goes to the model with your next prompt.",
            p.n.store_name, p.n.session.id, built.tokens
        ));
        Ok(())
    }

    /// Close a context picker still open (a read failed).
    fn close_context_picker(&mut self) {
        if matches!(
            &self.app.modal,
            Some(Modal::Picker(p)) if matches!(p.kind, Pick::ContextSession | Pick::ContextMode)
        ) {
            self.app.modal = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codesmith_core::context::{Block, Entry, Transcript, Who};
    use std::path::Path;

    fn sref(store: &'static str, id: &str, cwd: Option<&str>) -> SessionRef {
        SessionRef {
            store,
            id: id.into(),
            path: PathBuf::from("/x"),
            cwd: cwd.map(PathBuf::from),
            title: Some(format!("title {id}")),
            created: None,
            updated: 0,
            bytes: 2048,
            parent: None,
        }
    }

    fn prepared(turns: usize, budget: u64) -> Prepared {
        let mut entries = Vec::new();
        for i in 0..turns {
            entries.push(Entry {
                who: Who::User,
                time: None,
                blocks: vec![Block::Text(format!("prompt {i} {}", "word ".repeat(50)))],
            });
            entries.push(Entry {
                who: Who::Assistant,
                time: None,
                blocks: vec![Block::Text(format!("reply {i}"))],
            });
        }
        let t = Transcript {
            session: sref("claude-code", "s1", Some("/w")),
            tool_version: None,
            turns: entries,
            skipped: Default::default(),
        };
        let n = normal::normalise(&t, "Claude Code", &[], Path::new("/home/u"));
        let preview = normal::preview(&n, normal::DEFAULT_TURNS, budget);
        Prepared {
            n,
            preview,
            budget,
            turns: normal::DEFAULT_TURNS,
        }
    }

    #[test]
    fn arguments_parse_as_the_cli_takes_them() {
        assert_eq!(
            parse_args("").unwrap(),
            Args {
                spec: None,
                mode: None,
                turns: None
            }
        );
        assert_eq!(
            parse_args("claude-code:latest").unwrap(),
            Args {
                spec: Some("claude-code:latest".into()),
                mode: None,
                turns: None
            }
        );
        let a = parse_args("  claude-code:abc   --turns=3 ").unwrap();
        assert_eq!(a.mode, Some(Mode::Last(3)));
        assert_eq!(a.turns, Some(3));
        let a = parse_args("codesmith:latest --mode full").unwrap();
        assert_eq!(a.mode, Some(Mode::Full));
        for (bad, says) in [
            ("x:y --mode summary", "summary mode isn't built"),
            ("x:y --mode nope", "no mode"),
            ("x:y --turns", "needs a value"),
            ("x:y --turns lots", "takes a number"),
            ("x:y --turns 0", "at least 1"),
            ("x:y --mode full --turns 2", "--turns is for --mode last"),
            ("x:y z:w", "one STORE:SESSION"),
            ("x:y --images", "not --images"),
            ("--mode full", "name the session too"),
        ] {
            let e = parse_args(bad).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    #[test]
    fn the_modes_offered_are_the_built_ones_that_fit() {
        // Summary isn't offered until it is built.
        assert!(!MODES.contains(&"summary"));
        let p = prepared(3, 1_000_000);
        let ids: Vec<String> = mode_items(&p).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["last", "full"]);
        assert_eq!(mode_of("last", 4), Some(Mode::Last(4)));
        assert_eq!(mode_of("full", 4), Some(Mode::Full));
        assert_eq!(mode_of("summary", 4), None);
        // Over the budget, full isn't offered and last N says it keeps fewer.
        let p = prepared(30, 400);
        let items = mode_items(&p);
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["last"]);
        assert!(
            items[0].detail.contains("left out to fit"),
            "{:?}",
            items[0]
        );
        let note = preview_note(&p, "Claude Code");
        assert!(note.contains("Claude Code session s1"), "{note}");
        assert!(note.contains("First prompt: prompt 0"), "{note}");
        assert!(note.contains("Last reply: reply 29"), "{note}");
        assert!(note.contains("not as your message"));
    }

    #[test]
    fn the_session_rows_leave_out_the_session_importing() {
        let list = vec![
            (Place::Root, sref("codesmith", "ses_me", Some("/w"))),
            (Place::Root, sref("codesmith", "ses_other", Some("/w"))),
            (Place::Under, sref("claude-code", "ses_me", Some("/w/sub"))),
            (Place::Other, sref("claude-code", "x", None)),
        ];
        let rows = session_items(&list, "ses_me", Path::new("/home/u"));
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        // Another store's session may share an id: only CodeSmith's own is left out.
        assert_eq!(ids, ["ses_other", "ses_me", "x"]);
        assert!(rows[0].detail.ends_with("· here"), "{}", rows[0].detail);
        assert!(rows[1].detail.ends_with("· below here"));
        assert!(rows[2].detail.contains("(no folder)"));
        assert!(rows[2].detail.ends_with("· elsewhere"));
        assert!(rows[0].detail.contains("2 KiB"));
    }

    #[test]
    fn a_late_answer_of_an_earlier_step_is_dropped() {
        let mut f = Flow::default();
        f.start("ses_a", 10);
        let listing = f.step();
        assert!(f.current(listing));
        // The user picks again, or starts over, before the answer lands.
        let reading = f.step();
        assert!(!f.current(listing) && f.current(reading));
        f.start("ses_a", 3);
        assert!(!f.current(reading));
        assert_eq!(f.turns, 3);
        assert!(f.sessions.is_empty() && f.prepared.is_none() && f.store.is_none());
    }

    #[test]
    fn importing_waits_for_the_turn_and_refuses_another_session() {
        let mut f = Flow::default();
        f.start("ses_a", 10);
        // Nothing read: nothing to do.
        assert!(f.take_for("ses_a", true).unwrap().is_none());
        f.prepared = Some(Box::new(prepared(2, 1_000_000)));
        let e = f.take_for("ses_a", false).unwrap_err().to_string();
        assert!(e.contains("wait for the current turn"), "{e}");
        assert!(f.prepared.is_none(), "a refused import is read again");
        f.prepared = Some(Box::new(prepared(2, 1_000_000)));
        let e = f.take_for("ses_b", true).unwrap_err().to_string();
        assert!(e.contains("the session changed"), "{e}");
        f.prepared = Some(Box::new(prepared(2, 1_000_000)));
        let p = f.take_for("ses_a", true).unwrap().unwrap();
        assert_eq!(p.n.turns.len(), 2);
        assert!(
            f.take_for("ses_a", true).unwrap().is_none(),
            "imported once"
        );
    }

    /// Bounded stress: answers of many interleaved steps and restarts land
    /// in any order; only the latest step's is ever taken.
    #[test]
    fn stress_only_the_latest_steps_answer_is_taken() {
        let mut x: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut f = Flow::default();
        f.start("ses", 10);
        let mut pending: Vec<u64> = Vec::new();
        let mut taken = 0;
        for _ in 0..20_000 {
            match next() % 4 {
                0 => f.start("ses", 10),
                1 => pending.push(f.step()),
                _ if !pending.is_empty() => {
                    let at = (next() % pending.len() as u64) as usize;
                    let seq = pending.swap_remove(at);
                    let latest = f.seq;
                    if f.current(seq) {
                        assert_eq!(seq, latest);
                        taken += 1;
                    } else {
                        assert!(seq < latest);
                    }
                }
                _ => {}
            }
        }
        assert!(taken > 0);
    }

    #[test]
    fn rows_are_one_line_and_clipped() {
        // Bidi overrides and zero-width characters are dropped too.
        assert_eq!(one_line("ab\u{202e}cd\u{200b}e\u{2066}f", 80), "abcdef");
        assert_eq!(one_line("a\nb\t\u{1b}[31mc", 80), "a b [31mc");
        let long = one_line(&"x".repeat(200), 10);
        assert_eq!(long.chars().count(), 10);
        assert!(long.ends_with('…'));
        assert_eq!(one_line("", 5), "");
        assert_eq!(size(10), "1 KiB");
        assert_eq!(size(3 * 1024 * 1024 + 1), "3.0 MiB");
    }
}
