//! The `telchar configure` dashboard's state, keys and drawing (D92),
//! apart from the terminal and the system so it can be tested: what it
//! does to the system goes through [`Sys`].

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use std::path::PathBuf;
use telchar_core::hosting::{self, Settings};

/// A running background session as the dashboard shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub id: String,
    pub title: String,
    /// Its folder, as shown (`~/…`).
    pub folder: String,
    /// The phone that started or reopened it, if one did.
    pub by: Option<String>,
    /// When it started, in milliseconds.
    pub started: i64,
    /// Terminals attached to it now.
    pub attached: u32,
}

/// The host as the dashboard shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HostState {
    pub installed: bool,
    pub running: bool,
}

/// What the dashboard does to the system.
pub trait Sys {
    fn host(&self) -> HostState;
    /// Install the login service; where its file went.
    fn install(&mut self) -> Result<String, String>;
    fn uninstall(&mut self) -> Result<(), String>;
    fn restart(&mut self) -> Result<(), String>;
    fn sessions(&self) -> Vec<Running>;
    fn stop(&mut self, id: &str) -> Result<(), String>;
    fn save(&mut self, s: &Settings) -> Result<(), String>;
    /// Folders `query` completes to (values as typed, `~/…/`).
    fn complete(&self, query: &str) -> Vec<String>;
    /// Where the service file goes, as shown.
    fn service_file(&self) -> String;
    /// What the service manager is called ("launchd agent" or "systemd
    /// user service").
    fn service_kind(&self) -> &'static str;
}

/// A row the cursor can be on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Host,
    Folder(usize),
    AddFolder,
    Model,
    Agent,
    Limit,
    Session(usize),
}

/// Something that needs a yes or no.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Install,
    Uninstall,
    RemoveFolder(usize),
    Stop { id: String, title: String },
}

/// Which default a pick list sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Model,
    Agent,
}

/// What the keys go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Confirm(Ask),
    /// Typing a folder to add, and what Tab offered.
    AddFolder {
        text: String,
        offered: Vec<String>,
    },
    /// Picking a default: the filter typed and the cursor in what matches.
    Pick {
        which: Which,
        filter: String,
        cursor: usize,
    },
}

/// What the terminal loop should do after a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    Quit,
    /// Leave the dashboard's screen and attach to this session.
    Attach {
        id: String,
        title: String,
    },
}

/// The label for "no default set" in a pick list.
pub const TELCHAR_DEFAULT: &str = "Telchar's default";

pub struct Dash {
    pub settings: Settings,
    pub home: PathBuf,
    pub host: HostState,
    pub sessions: Vec<Running>,
    pub models: Vec<String>,
    pub agents: Vec<String>,
    pub cursor: Row,
    pub mode: Mode,
    /// The last thing done, or what went wrong.
    pub note: String,
    /// Now, in milliseconds (for how long sessions have run).
    pub now: i64,
}

impl Dash {
    pub fn new(
        settings: Settings,
        home: PathBuf,
        models: Vec<String>,
        agents: Vec<String>,
        sys: &dyn Sys,
    ) -> Dash {
        let host = sys.host();
        Dash {
            settings,
            home,
            host,
            sessions: sys.sessions(),
            models,
            agents,
            cursor: Row::Host,
            // The first time, offer to install the host.
            mode: if host.installed {
                Mode::Normal
            } else {
                Mode::Confirm(Ask::Install)
            },
            note: String::new(),
            now: 0,
        }
    }

    /// Look at the host and its sessions again.
    pub fn refresh(&mut self, sys: &dyn Sys) {
        self.host = sys.host();
        self.sessions = sys.sessions();
        self.cursor = self.clamp(self.cursor);
    }

    /// Every row, in order.
    pub fn rows(&self) -> Vec<Row> {
        let mut v = vec![Row::Host];
        v.extend((0..self.settings.folders.len()).map(Row::Folder));
        v.extend([Row::AddFolder, Row::Model, Row::Agent, Row::Limit]);
        v.extend((0..self.sessions.len()).map(Row::Session));
        v
    }

    /// `r`, or the nearest row that still exists.
    fn clamp(&self, r: Row) -> Row {
        match r {
            Row::Folder(i) if i >= self.settings.folders.len() => {
                match self.settings.folders.len() {
                    0 => Row::AddFolder,
                    n => Row::Folder(n - 1),
                }
            }
            Row::Session(i) if i >= self.sessions.len() => match self.sessions.len() {
                0 => Row::Limit,
                n => Row::Session(n - 1),
            },
            r => r,
        }
    }

    fn step(&mut self, by: isize) {
        let rows = self.rows();
        let at = rows.iter().position(|r| *r == self.cursor).unwrap_or(0) as isize;
        let next = (at + by).clamp(0, rows.len() as isize - 1);
        self.cursor = rows[next as usize];
    }

    /// The first row of the next section (wrapping).
    fn next_section(&mut self) {
        let section = |r: Row| match r {
            Row::Host => 0,
            Row::Folder(_) | Row::AddFolder => 1,
            Row::Model | Row::Agent | Row::Limit => 2,
            Row::Session(_) => 3,
        };
        let rows = self.rows();
        let here = section(self.cursor);
        self.cursor = rows
            .iter()
            .copied()
            .find(|r| section(*r) > here)
            .unwrap_or(Row::Host);
    }

    fn saved(&mut self, sys: &mut dyn Sys, what: String) {
        self.note = match sys.save(&self.settings) {
            Ok(()) => what,
            Err(e) => format!("Couldn't save: {e}"),
        };
    }

    /// The choices a pick list offers, all of them.
    pub fn choices(&self, which: Which) -> Vec<String> {
        let mut v = vec![TELCHAR_DEFAULT.to_string()];
        v.extend(match which {
            Which::Model => self.models.iter().cloned(),
            Which::Agent => self.agents.iter().cloned(),
        });
        v
    }

    /// The choices matching `filter` (case ignored; the default always).
    pub fn matching(&self, which: Which, filter: &str) -> Vec<String> {
        let f = filter.to_lowercase();
        self.choices(which)
            .into_iter()
            .filter(|c| c == TELCHAR_DEFAULT || c.to_lowercase().contains(&f))
            .collect()
    }

    pub fn key(&mut self, k: KeyEvent, sys: &mut dyn Sys) -> Action {
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
            return Action::Quit;
        }
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => self.normal(k, sys),
            Mode::Confirm(ask) => {
                self.confirm(ask, k, sys);
                Action::None
            }
            Mode::AddFolder { text, offered } => {
                self.typing(text, offered, k, sys);
                Action::None
            }
            Mode::Pick {
                which,
                filter,
                cursor,
            } => {
                self.picking(which, filter, cursor, k, sys);
                Action::None
            }
        }
    }

    fn normal(&mut self, k: KeyEvent, sys: &mut dyn Sys) -> Action {
        use KeyCode::*;
        match (k.code, self.cursor) {
            (Char('q') | Esc, _) => return Action::Quit,
            (Up | Char('k'), _) => self.step(-1),
            (Down | Char('j'), _) => self.step(1),
            (Tab, _) => self.next_section(),
            (Enter | Char('i'), Row::Host) if !self.host.installed => {
                self.mode = Mode::Confirm(Ask::Install)
            }
            (Char('u'), Row::Host) if self.host.installed => {
                self.mode = Mode::Confirm(Ask::Uninstall)
            }
            (Char('r'), Row::Host) if self.host.installed => {
                self.note = match sys.restart() {
                    Ok(()) => "The host restarted.".into(),
                    Err(e) => format!("Couldn't restart the host: {e}"),
                };
                self.refresh(sys);
            }
            (Char('d') | Delete | Backspace, Row::Folder(i)) => {
                self.mode = Mode::Confirm(Ask::RemoveFolder(i))
            }
            (Enter | Char('a'), Row::AddFolder) => {
                self.mode = Mode::AddFolder {
                    text: "~/".into(),
                    offered: Vec::new(),
                }
            }
            (Enter, Row::Model) | (Enter, Row::Agent) => {
                let which = if self.cursor == Row::Model {
                    Which::Model
                } else {
                    Which::Agent
                };
                let current = match which {
                    Which::Model => self.settings.model.clone(),
                    Which::Agent => self.settings.agent.clone(),
                };
                let cursor = current
                    .and_then(|c| self.choices(which).iter().position(|x| *x == c))
                    .unwrap_or(0);
                self.mode = Mode::Pick {
                    which,
                    filter: String::new(),
                    cursor,
                };
            }
            (Char('+') | Char('=') | Right, Row::Limit) => {
                self.settings.set_limit(self.settings.limit + 1);
                let n = self.settings.limit;
                self.saved(sys, format!("The limit is {n}."));
            }
            (Char('-') | Left, Row::Limit) => {
                self.settings
                    .set_limit(self.settings.limit.saturating_sub(1));
                let n = self.settings.limit;
                self.saved(sys, format!("The limit is {n}."));
            }
            (Enter | Char('a'), Row::Session(i)) => {
                if let Some(s) = self.sessions.get(i) {
                    return Action::Attach {
                        id: s.id.clone(),
                        title: s.title.clone(),
                    };
                }
            }
            (Char('s'), Row::Session(i)) => {
                if let Some(s) = self.sessions.get(i) {
                    self.mode = Mode::Confirm(Ask::Stop {
                        id: s.id.clone(),
                        title: s.title.clone(),
                    });
                }
            }
            _ => {}
        }
        Action::None
    }

    fn confirm(&mut self, ask: Ask, k: KeyEvent, sys: &mut dyn Sys) {
        match k.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {}
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc | KeyCode::Enter => {
                if ask == Ask::Install && !self.host.installed {
                    self.note = "Not installed: the phone can't start sessions until the host is (Enter on Host installs it).".into();
                }
                return;
            }
            _ => {
                self.mode = Mode::Confirm(ask);
                return;
            }
        }
        match ask {
            Ask::Install => {
                self.note = match sys.install() {
                    Ok(file) => format!("Installed the host ({file}). It starts at login."),
                    Err(e) => format!("Couldn't install the host: {e}"),
                };
            }
            Ask::Uninstall => {
                let mut failed = Vec::new();
                for s in self.sessions.clone() {
                    if let Err(e) = sys.stop(&s.id) {
                        failed.push(format!("{}: {e}", s.title));
                    }
                }
                self.note = match sys.uninstall() {
                    Ok(()) if failed.is_empty() => "Uninstalled the host.".into(),
                    Ok(()) => format!(
                        "Uninstalled the host, but couldn't stop {}",
                        failed.join("; ")
                    ),
                    Err(e) => format!("Couldn't uninstall the host: {e}"),
                };
            }
            Ask::RemoveFolder(i) => {
                if let Some(f) = self.settings.remove(i) {
                    let shown = hosting::shown(&f, &self.home);
                    self.saved(sys, format!("Removed {shown}."));
                }
            }
            Ask::Stop { id, title } => {
                self.note = match sys.stop(&id) {
                    Ok(()) => format!("Stopped \"{title}\"."),
                    Err(e) => format!("Couldn't stop \"{title}\": {e}"),
                };
            }
        }
        self.refresh(sys);
    }

    fn typing(&mut self, mut text: String, offered: Vec<String>, k: KeyEvent, sys: &mut dyn Sys) {
        match k.code {
            KeyCode::Esc => return,
            KeyCode::Enter => {
                let added = self.settings.add(&text, &self.home);
                match added {
                    Ok(f) => {
                        let shown = hosting::shown(&f, &self.home);
                        let i = self.settings.folders.iter().position(|x| *x == f);
                        self.saved(sys, format!("Added {shown}."));
                        if let Some(i) = i {
                            self.cursor = Row::Folder(i);
                        }
                    }
                    Err(e) => {
                        self.note = e.to_string();
                        self.mode = Mode::AddFolder { text, offered };
                    }
                }
                return;
            }
            KeyCode::Tab => {
                let found = sys.complete(&text);
                match found.as_slice() {
                    [] => {
                        self.mode = Mode::AddFolder {
                            text,
                            offered: Vec::new(),
                        };
                    }
                    [one] => {
                        self.mode = Mode::AddFolder {
                            text: one.clone(),
                            offered: Vec::new(),
                        };
                    }
                    many => {
                        let common = common_prefix(many);
                        if common.len() > text.len() {
                            text = common;
                        }
                        self.mode = Mode::AddFolder {
                            text,
                            offered: many.to_vec(),
                        };
                    }
                }
                return;
            }
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char(c) if !c.is_control() => text.push(c),
            _ => {}
        }
        self.mode = Mode::AddFolder {
            text,
            offered: Vec::new(),
        };
    }

    fn picking(
        &mut self,
        which: Which,
        mut filter: String,
        mut cursor: usize,
        k: KeyEvent,
        sys: &mut dyn Sys,
    ) {
        let shown = self.matching(which, &filter);
        match k.code {
            KeyCode::Esc => return,
            KeyCode::Up => cursor = cursor.saturating_sub(1),
            KeyCode::Down => cursor = (cursor + 1).min(shown.len().saturating_sub(1)),
            KeyCode::Enter => {
                let Some(choice) = shown.get(cursor) else {
                    return;
                };
                let value = (choice != TELCHAR_DEFAULT).then(|| choice.clone());
                let what = match which {
                    Which::Model => {
                        self.settings.model = value;
                        "model"
                    }
                    Which::Agent => {
                        self.settings.agent = value;
                        "agent"
                    }
                };
                self.saved(
                    sys,
                    format!("The phone's sessions start with {choice} as the {what}."),
                );
                return;
            }
            KeyCode::Backspace => {
                filter.pop();
                cursor = 0;
            }
            KeyCode::Char(c) if !c.is_control() => {
                filter.push(c);
                cursor = 0;
            }
            _ => {}
        }
        self.mode = Mode::Pick {
            which,
            filter,
            cursor,
        };
    }

    /// The question a confirmation asks.
    pub fn question(&self, ask: &Ask, sys: &dyn Sys) -> String {
        match ask {
            Ask::Install => format!(
                "Install the host? It's a {} ({}) that runs `telchar __host` at login and keeps background sessions running, so your phone can start and reopen them. Uninstall it here any time (u on Host). y/n",
                sys.service_kind(),
                sys.service_file()
            ),
            Ask::Uninstall => {
                let n = self.sessions.len();
                let running = match n {
                    0 => String::new(),
                    1 => " The background session running stops.".into(),
                    n => format!(" The {n} background sessions running stop."),
                };
                format!("Uninstall the host? Its login service is removed.{running} y/n")
            }
            Ask::RemoveFolder(i) => format!(
                "Remove {} from the allowed folders? Sessions running there keep running. y/n",
                self.settings
                    .folders
                    .get(*i)
                    .map(|f| hosting::shown(f, &self.home))
                    .unwrap_or_default()
            ),
            Ask::Stop { title, .. } => format!("Stop \"{title}\"? y/n"),
        }
    }

    /// Every line the dashboard shows, with which row each is (for the
    /// cursor).
    pub fn lines(&self, sys: &dyn Sys) -> Vec<(Option<Row>, Line<'static>)> {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let dim = Style::default().add_modifier(Modifier::DIM);
        let mut out: Vec<(Option<Row>, Line<'static>)> = Vec::new();
        let mut text = |row: Option<Row>, spans: Vec<Span<'static>>| {
            out.push((row, Line::from(spans)));
        };
        text(
            None,
            vec![
                Span::styled("Telchar configure", bold),
                Span::styled("  background sessions your phone can start", dim),
            ],
        );
        text(None, vec![]);
        // The host.
        let state = match (self.host.installed, self.host.running) {
            (false, _) => "not installed",
            (true, true) => "installed, running",
            (true, false) => "installed, not running",
        };
        let keys = if self.host.installed {
            "r restart  u uninstall"
        } else {
            "Enter install"
        };
        text(
            Some(Row::Host),
            vec![
                Span::styled("Host      ", bold),
                Span::raw(state.to_string()),
                Span::styled(format!("   {keys}"), dim),
            ],
        );
        text(None, vec![]);
        // The folders.
        text(
            None,
            vec![
                Span::styled("Folders   ", bold),
                Span::styled(
                    "the phone may start sessions in these, or any folder under one",
                    dim,
                ),
            ],
        );
        for (i, f) in self.settings.folders.iter().enumerate() {
            let gone = !std::path::Path::new(f).is_dir();
            let mut spans = vec![Span::raw(format!(
                "          {}",
                hosting::shown(f, &self.home)
            ))];
            if gone {
                spans.push(Span::raw("  (gone)"));
            }
            if self.cursor == Row::Folder(i) {
                spans.push(Span::styled("   d remove", dim));
            }
            text(Some(Row::Folder(i)), spans);
        }
        let none = if self.settings.folders.is_empty() {
            "  (none yet: the phone can't start sessions)"
        } else {
            ""
        };
        text(
            Some(Row::AddFolder),
            vec![
                Span::raw("          + add a folder".to_string()),
                Span::styled(none.to_string(), dim),
            ],
        );
        text(None, vec![]);
        // The defaults and the limit.
        let or_default = |v: &Option<String>| v.clone().unwrap_or_else(|| TELCHAR_DEFAULT.into());
        text(
            Some(Row::Model),
            vec![
                Span::styled("Model     ", bold),
                Span::raw(or_default(&self.settings.model)),
                Span::styled("   Enter change", dim),
            ],
        );
        text(
            Some(Row::Agent),
            vec![
                Span::styled("Agent     ", bold),
                Span::raw(or_default(&self.settings.agent)),
                Span::styled("   Enter change", dim),
            ],
        );
        text(
            Some(Row::Limit),
            vec![
                Span::styled("Limit     ", bold),
                Span::raw(format!(
                    "{} background session{} at once",
                    self.settings.limit,
                    if self.settings.limit == 1 { "" } else { "s" }
                )),
                Span::styled("   - +", dim),
            ],
        );
        text(None, vec![]);
        // The running sessions.
        text(
            None,
            vec![
                Span::styled("Running   ", bold),
                Span::styled(
                    if self.sessions.is_empty() {
                        "no background sessions".to_string()
                    } else {
                        format!("{} of {}", self.sessions.len(), self.settings.limit)
                    },
                    dim,
                ),
            ],
        );
        for (i, s) in self.sessions.iter().enumerate() {
            let by = s.by.clone().unwrap_or_else(|| "this Mac".into());
            let mut spans = vec![Span::raw(format!(
                "          {}  {}  {}  {}",
                s.title,
                s.folder,
                by,
                age(self.now - s.started)
            ))];
            if s.attached > 0 {
                spans.push(Span::raw("  attached".to_string()));
            }
            if self.cursor == Row::Session(i) {
                spans.push(Span::styled("   Enter attach  s stop", dim));
            }
            text(Some(Row::Session(i)), spans);
        }
        text(None, vec![]);
        // What the keys do now.
        match &self.mode {
            Mode::Normal => {
                if !self.note.is_empty() {
                    text(None, vec![Span::raw(self.note.clone())]);
                }
                text(
                    None,
                    vec![Span::styled(
                        "↑↓ move  Tab next section  q close (the host keeps running)",
                        dim,
                    )],
                );
            }
            Mode::Confirm(ask) => {
                if !self.note.is_empty() {
                    text(None, vec![Span::raw(self.note.clone())]);
                }
                text(None, vec![Span::styled(self.question(ask, sys), bold)]);
            }
            Mode::AddFolder { text: t, offered } => {
                if !self.note.is_empty() {
                    text(None, vec![Span::raw(self.note.clone())]);
                }
                text(
                    None,
                    vec![Span::styled("Add a folder: ", bold), Span::raw(t.clone())],
                );
                if !offered.is_empty() {
                    let more = offered.len().saturating_sub(8);
                    let mut list = offered
                        .iter()
                        .take(8)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("  ");
                    if more > 0 {
                        list.push_str(&format!("  (+{more})"));
                    }
                    text(None, vec![Span::styled(list, dim)]);
                }
                text(
                    None,
                    vec![Span::styled("Tab completes  Enter adds  Esc cancels", dim)],
                );
            }
            Mode::Pick {
                which,
                filter,
                cursor,
            } => {
                let label = match which {
                    Which::Model => "Model",
                    Which::Agent => "Agent",
                };
                text(
                    None,
                    vec![
                        Span::styled(format!("{label} for the phone's sessions: "), bold),
                        Span::raw(filter.clone()),
                    ],
                );
                let shown = self.matching(*which, filter);
                let start = cursor.saturating_sub(9);
                for (i, c) in shown.iter().enumerate().skip(start).take(10) {
                    let mark = if i == *cursor { "> " } else { "  " };
                    let style = if i == *cursor {
                        Style::default().add_modifier(Modifier::REVERSED)
                    } else {
                        Style::default()
                    };
                    text(None, vec![Span::styled(format!("  {mark}{c}"), style)]);
                }
                text(
                    None,
                    vec![Span::styled(
                        "type to filter  ↑↓ move  Enter choose  Esc cancel",
                        dim,
                    )],
                );
            }
        }
        out
    }

    pub fn draw(&self, f: &mut Frame, sys: &dyn Sys) {
        let area = f.area();
        let lines: Vec<Line> = self
            .lines(sys)
            .into_iter()
            .map(|(row, line)| {
                if self.mode == Mode::Normal && row == Some(self.cursor) {
                    line.style(Style::default().add_modifier(Modifier::REVERSED))
                } else {
                    line
                }
            })
            .collect();
        let p = Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false });
        f.render_widget(p, Rect { ..area });
    }
}

/// How long `ms` is, briefly.
pub fn age(ms: i64) -> String {
    let s = (ms / 1000).max(0);
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86_399 => format!("{}h {}m", s / 3600, s % 3600 / 60),
        _ => format!("{}d {}h", s / 86_400, s % 86_400 / 3600),
    }
}

/// The longest start every one of `v` shares (on char boundaries).
pub fn common_prefix(v: &[String]) -> String {
    let Some(first) = v.first() else {
        return String::new();
    };
    let mut end = first.len();
    for s in &v[1..] {
        end = first
            .char_indices()
            .zip(s.chars())
            .take_while(|((_, a), b)| a == b)
            .last()
            .map(|((i, a), _)| i + a.len_utf8())
            .unwrap_or(0)
            .min(end);
    }
    first[..end].to_string()
}

#[cfg(test)]
#[path = "dash_tests.rs"]
mod tests;
