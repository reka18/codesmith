use super::*;
use ratatui::crossterm::event::KeyEventKind;
use ratatui::crossterm::event::KeyEventState;

#[derive(Default)]
struct Fake {
    host: HostState,
    sessions: Vec<Running>,
    saved: Vec<Settings>,
    did: Vec<String>,
    fail_save: bool,
    fail_install: bool,
    completions: Vec<String>,
}

impl Sys for Fake {
    fn host(&self) -> HostState {
        self.host
    }
    fn install(&mut self) -> Result<String, String> {
        self.did.push("install".into());
        if self.fail_install {
            return Err("no tmux".into());
        }
        self.host = HostState {
            installed: true,
            running: true,
        };
        Ok("~/Library/LaunchAgents/x.plist".into())
    }
    fn uninstall(&mut self) -> Result<(), String> {
        self.did.push("uninstall".into());
        self.host = HostState::default();
        Ok(())
    }
    fn restart(&mut self) -> Result<(), String> {
        self.did.push("restart".into());
        Ok(())
    }
    fn sessions(&self) -> Vec<Running> {
        self.sessions.clone()
    }
    fn stop(&mut self, id: &str) -> Result<(), String> {
        self.did.push(format!("stop {id}"));
        self.sessions.retain(|s| s.id != id);
        Ok(())
    }
    fn save(&mut self, s: &Settings) -> Result<(), String> {
        if self.fail_save {
            return Err("disk full".into());
        }
        self.saved.push(s.clone());
        Ok(())
    }
    fn complete(&self, query: &str) -> Vec<String> {
        self.completions
            .iter()
            .filter(|c| c.starts_with(query))
            .cloned()
            .collect()
    }
    fn service_file(&self) -> String {
        "~/Library/LaunchAgents/x.plist".into()
    }
    fn service_kind(&self) -> &'static str {
        "launchd agent"
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    }
}

fn ch(c: char) -> KeyEvent {
    key(KeyCode::Char(c))
}

fn session(id: &str, title: &str) -> Running {
    Running {
        id: id.into(),
        title: title.into(),
        folder: "~/code/app".into(),
        by: Some("My Phone".into()),
        started: 0,
        attached: 0,
    }
}

struct World {
    _dir: tempfile::TempDir,
    home: PathBuf,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join("code/app")).unwrap();
    std::fs::create_dir_all(home.join("code/site")).unwrap();
    World {
        home: home.canonicalize().unwrap(),
        _dir: dir,
    }
}

fn installed() -> Fake {
    Fake {
        host: HostState {
            installed: true,
            running: true,
        },
        ..Fake::default()
    }
}

fn dash(w: &World, sys: &Fake) -> Dash {
    Dash::new(
        Settings::default(),
        w.home.clone(),
        vec![
            "prov/model-a".into(),
            "prov/model-b".into(),
            "other/big".into(),
        ],
        vec!["build".into(), "plan".into()],
        sys,
    )
}

fn screen(d: &Dash, sys: &Fake) -> String {
    d.lines(sys)
        .into_iter()
        .map(|(_, l)| l.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn type_text(d: &mut Dash, sys: &mut Fake, s: &str) {
    for c in s.chars() {
        d.key(ch(c), sys);
    }
}

#[test]
fn the_first_time_it_offers_to_install_the_host_and_says_what_that_is() {
    let w = world();
    let mut sys = Fake::default();
    let mut d = dash(&w, &sys);
    assert_eq!(d.mode, Mode::Confirm(Ask::Install));
    let s = screen(&d, &sys);
    assert!(s.contains("Install the host?"), "{s}");
    assert!(
        s.contains("launchd agent (~/Library/LaunchAgents/x.plist)"),
        "{s}"
    );
    assert!(s.contains("Uninstall it here any time"), "{s}");
    d.key(ch('y'), &mut sys);
    assert_eq!(sys.did, vec!["install"]);
    assert!(d.host.installed && d.host.running);
    assert!(d.note.starts_with("Installed the host"), "{}", d.note);
    assert!(screen(&d, &sys).contains("installed, running"));
}

#[test]
fn declining_the_install_says_what_that_means_and_installs_nothing() {
    let w = world();
    let mut sys = Fake::default();
    let mut d = dash(&w, &sys);
    d.key(ch('n'), &mut sys);
    assert!(sys.did.is_empty());
    assert_eq!(d.mode, Mode::Normal);
    assert!(d.note.contains("can't start sessions"), "{}", d.note);
    assert!(screen(&d, &sys).contains("not installed"));
    // Enter on Host offers it again.
    d.key(key(KeyCode::Enter), &mut sys);
    assert_eq!(d.mode, Mode::Confirm(Ask::Install));
}

#[test]
fn an_install_that_fails_says_why() {
    let w = world();
    let mut sys = Fake {
        fail_install: true,
        ..Fake::default()
    };
    let mut d = dash(&w, &sys);
    d.key(ch('y'), &mut sys);
    assert_eq!(d.note, "Couldn't install the host: no tmux");
    assert!(!d.host.installed);
}

#[test]
fn other_keys_while_asked_keep_asking() {
    let w = world();
    let mut sys = Fake::default();
    let mut d = dash(&w, &sys);
    d.key(ch('x'), &mut sys);
    d.key(key(KeyCode::Down), &mut sys);
    assert_eq!(d.mode, Mode::Confirm(Ask::Install));
    assert!(sys.did.is_empty());
}

#[test]
fn a_folder_is_added_with_completion_and_saved() {
    let w = world();
    let mut sys = installed();
    sys.completions = vec!["~/code/app/".into(), "~/code/site/".into()];
    let mut d = dash(&w, &sys);
    d.key(key(KeyCode::Down), &mut sys);
    assert_eq!(d.cursor, Row::AddFolder);
    assert!(screen(&d, &sys).contains("(none yet: the phone can't start sessions)"));
    d.key(key(KeyCode::Enter), &mut sys);
    // It starts at `~/`; Tab offers both, then a letter and Tab completes.
    type_text(&mut d, &mut sys, "code/");
    d.key(key(KeyCode::Tab), &mut sys);
    let s = screen(&d, &sys);
    assert!(s.contains("~/code/app/  ~/code/site/"), "{s}");
    type_text(&mut d, &mut sys, "a");
    d.key(key(KeyCode::Tab), &mut sys);
    assert_eq!(
        d.mode,
        Mode::AddFolder {
            text: "~/code/app/".into(),
            offered: vec![]
        }
    );
    d.key(key(KeyCode::Enter), &mut sys);
    let want = w.home.join("code/app").display().to_string();
    assert_eq!(d.settings.folders, vec![want.clone()]);
    assert_eq!(sys.saved.last().unwrap().folders, vec![want]);
    assert_eq!(d.note, "Added ~/code/app.");
    assert_eq!(d.cursor, Row::Folder(0));
    assert!(screen(&d, &sys).contains("~/code/app"));
}

#[test]
fn a_folder_that_cant_be_added_says_why_and_keeps_the_text() {
    let w = world();
    let mut sys = installed();
    let mut d = dash(&w, &sys);
    d.cursor = Row::AddFolder;
    d.key(key(KeyCode::Enter), &mut sys);
    // `~/` itself is the home folder.
    d.key(key(KeyCode::Enter), &mut sys);
    assert!(
        d.note.contains("isn't under your home folder"),
        "{}",
        d.note
    );
    assert!(matches!(d.mode, Mode::AddFolder { .. }));
    type_text(&mut d, &mut sys, "nope");
    d.key(key(KeyCode::Enter), &mut sys);
    assert!(d.note.contains("isn't a folder"), "{}", d.note);
    // Esc leaves without adding.
    d.key(key(KeyCode::Esc), &mut sys);
    assert_eq!(d.mode, Mode::Normal);
    assert!(d.settings.folders.is_empty());
    assert!(sys.saved.is_empty());
}

#[test]
fn removing_a_folder_asks_first() {
    let w = world();
    let mut sys = installed();
    let mut d = dash(&w, &sys);
    d.settings.add("~/code/app", &w.home).unwrap();
    d.settings.add("~/code/site", &w.home).unwrap();
    d.cursor = Row::Folder(1);
    d.key(ch('d'), &mut sys);
    assert!(screen(&d, &sys).contains("Remove ~/code/site from the allowed folders?"));
    d.key(ch('n'), &mut sys);
    assert_eq!(d.settings.folders.len(), 2);
    d.key(ch('d'), &mut sys);
    d.key(ch('y'), &mut sys);
    assert_eq!(d.settings.folders.len(), 1);
    assert_eq!(d.note, "Removed ~/code/site.");
    // The cursor stays on a row that's there.
    assert_eq!(d.cursor, Row::Folder(0));
    assert_eq!(sys.saved.last().unwrap().folders.len(), 1);
}

#[test]
fn the_limit_moves_within_range_and_is_saved() {
    let w = world();
    let mut sys = installed();
    let mut d = dash(&w, &sys);
    d.cursor = Row::Limit;
    d.key(ch('+'), &mut sys);
    assert_eq!(d.settings.limit, 6);
    assert_eq!(d.note, "The limit is 6.");
    for _ in 0..20 {
        d.key(ch('-'), &mut sys);
    }
    assert_eq!(d.settings.limit, 1);
    assert!(screen(&d, &sys).contains("1 background session at once"));
    for _ in 0..100 {
        d.key(key(KeyCode::Right), &mut sys);
    }
    assert_eq!(d.settings.limit, hosting::MAX_LIMIT);
    assert_eq!(sys.saved.last().unwrap().limit, hosting::MAX_LIMIT);
}

#[test]
fn a_save_that_fails_says_so() {
    let w = world();
    let mut sys = installed();
    sys.fail_save = true;
    let mut d = dash(&w, &sys);
    d.cursor = Row::Limit;
    d.key(ch('+'), &mut sys);
    assert_eq!(d.note, "Couldn't save: disk full");
}

#[test]
fn the_model_is_picked_from_a_filtered_list_or_left_to_telchar() {
    let w = world();
    let mut sys = installed();
    let mut d = dash(&w, &sys);
    d.cursor = Row::Model;
    d.key(key(KeyCode::Enter), &mut sys);
    type_text(&mut d, &mut sys, "MODEL-B");
    // The default stays offered; what doesn't match goes.
    assert_eq!(
        d.matching(Which::Model, "MODEL-B"),
        vec![TELCHAR_DEFAULT.to_string(), "prov/model-b".into()]
    );
    d.key(key(KeyCode::Down), &mut sys);
    d.key(key(KeyCode::Enter), &mut sys);
    assert_eq!(d.settings.model.as_deref(), Some("prov/model-b"));
    assert_eq!(
        sys.saved.last().unwrap().model.as_deref(),
        Some("prov/model-b")
    );
    assert!(screen(&d, &sys).contains("Model     prov/model-b"));
    // Opening again starts on the current one; the first choice clears it.
    d.key(key(KeyCode::Enter), &mut sys);
    assert!(matches!(d.mode, Mode::Pick { cursor: 2, .. }));
    for _ in 0..5 {
        d.key(key(KeyCode::Up), &mut sys);
    }
    d.key(key(KeyCode::Enter), &mut sys);
    assert_eq!(d.settings.model, None);
}

#[test]
fn the_agent_is_picked_and_esc_changes_nothing() {
    let w = world();
    let mut sys = installed();
    let mut d = dash(&w, &sys);
    d.cursor = Row::Agent;
    d.key(key(KeyCode::Enter), &mut sys);
    d.key(key(KeyCode::Esc), &mut sys);
    assert_eq!(d.settings.agent, None);
    assert!(sys.saved.is_empty());
    d.key(key(KeyCode::Enter), &mut sys);
    type_text(&mut d, &mut sys, "plan");
    d.key(key(KeyCode::Down), &mut sys);
    d.key(key(KeyCode::Enter), &mut sys);
    assert_eq!(d.settings.agent.as_deref(), Some("plan"));
    // A filter matching nothing leaves only the default; Down stays on it.
    d.key(key(KeyCode::Enter), &mut sys);
    type_text(&mut d, &mut sys, "zzz");
    for _ in 0..3 {
        d.key(key(KeyCode::Down), &mut sys);
    }
    d.key(key(KeyCode::Enter), &mut sys);
    assert_eq!(d.settings.agent, None);
}

#[test]
fn running_sessions_show_who_and_how_long_and_attach_or_stop() {
    let w = world();
    let mut sys = installed();
    sys.sessions = vec![session("ses_a", "fix it"), session("ses_b", "docs")];
    let mut d = dash(&w, &sys);
    d.now = 3 * 60 * 1000;
    let s = screen(&d, &sys);
    assert!(s.contains("Running   2 of 5"), "{s}");
    assert!(s.contains("fix it  ~/code/app  My Phone  3m"), "{s}");
    d.cursor = Row::Session(0);
    assert_eq!(
        d.key(key(KeyCode::Enter), &mut sys),
        Action::Attach {
            id: "ses_a".into(),
            title: "fix it".into()
        }
    );
    d.cursor = Row::Session(1);
    d.key(ch('s'), &mut sys);
    assert!(screen(&d, &sys).contains("Stop \"docs\"? y/n"));
    d.key(ch('y'), &mut sys);
    assert_eq!(sys.did, vec!["stop ses_b"]);
    assert_eq!(d.note, "Stopped \"docs\".");
    assert_eq!(d.sessions.len(), 1);
    assert_eq!(d.cursor, Row::Session(0));
}

#[test]
fn uninstalling_says_the_sessions_stop_and_stops_them() {
    let w = world();
    let mut sys = installed();
    sys.sessions = vec![session("ses_a", "fix it"), session("ses_b", "docs")];
    let mut d = dash(&w, &sys);
    d.key(ch('u'), &mut sys);
    let s = screen(&d, &sys);
    assert!(s.contains("Uninstall the host?"), "{s}");
    assert!(s.contains("The 2 background sessions running stop."), "{s}");
    d.key(ch('y'), &mut sys);
    assert_eq!(sys.did, vec!["stop ses_a", "stop ses_b", "uninstall"]);
    assert_eq!(d.note, "Uninstalled the host.");
    assert!(!d.host.installed);
    assert!(d.sessions.is_empty());
}

#[test]
fn host_keys_only_do_what_fits_the_hosts_state() {
    let w = world();
    let mut sys = installed();
    let mut d = dash(&w, &sys);
    // Installed: Enter doesn't reinstall.
    d.key(key(KeyCode::Enter), &mut sys);
    assert_eq!(d.mode, Mode::Normal);
    d.key(ch('r'), &mut sys);
    assert_eq!(sys.did, vec!["restart"]);
    assert_eq!(d.note, "The host restarted.");
    // Not installed: no restart, no uninstall.
    let mut sys = Fake::default();
    let mut d = dash(&w, &sys);
    d.key(key(KeyCode::Esc), &mut sys);
    d.key(ch('r'), &mut sys);
    d.key(ch('u'), &mut sys);
    assert!(sys.did.is_empty());
    assert_eq!(d.mode, Mode::Normal);
}

#[test]
fn moving_covers_every_row_and_tab_jumps_sections() {
    let w = world();
    let mut sys = installed();
    sys.sessions = vec![session("ses_a", "t")];
    let mut d = dash(&w, &sys);
    d.settings.add("~/code/app", &w.home).unwrap();
    let mut seen = vec![d.cursor];
    for _ in 0..20 {
        d.key(key(KeyCode::Down), &mut sys);
        if seen.last() != Some(&d.cursor) {
            seen.push(d.cursor);
        }
    }
    assert_eq!(seen, d.rows());
    // Up past the top stays at the top.
    for _ in 0..30 {
        d.key(ch('k'), &mut sys);
    }
    assert_eq!(d.cursor, Row::Host);
    let mut tabs = Vec::new();
    for _ in 0..4 {
        d.key(key(KeyCode::Tab), &mut sys);
        tabs.push(d.cursor);
    }
    assert_eq!(
        tabs,
        vec![Row::Folder(0), Row::Model, Row::Session(0), Row::Host]
    );
}

#[test]
fn q_esc_and_ctrl_c_close_and_closing_says_the_host_keeps_running() {
    let w = world();
    let mut sys = installed();
    let mut d = dash(&w, &sys);
    assert!(screen(&d, &sys).contains("q close (the host keeps running)"));
    assert_eq!(d.key(ch('q'), &mut sys), Action::Quit);
    assert_eq!(d.key(key(KeyCode::Esc), &mut sys), Action::Quit);
    // Esc in a mode leaves the mode, not the dashboard.
    d.cursor = Row::AddFolder;
    d.key(key(KeyCode::Enter), &mut sys);
    assert_eq!(d.key(key(KeyCode::Esc), &mut sys), Action::None);
    // Ctrl-C always closes, even while typing.
    d.key(key(KeyCode::Enter), &mut sys);
    let ctrl_c = KeyEvent {
        modifiers: KeyModifiers::CONTROL,
        ..ch('c')
    };
    assert_eq!(d.key(ctrl_c, &mut sys), Action::Quit);
}

#[test]
fn a_listed_folder_that_went_away_is_marked() {
    let w = world();
    let sys = installed();
    let mut d = dash(&w, &sys);
    d.settings.add("~/code/site", &w.home).unwrap();
    std::fs::remove_dir(w.home.join("code/site")).unwrap();
    assert!(screen(&d, &sys).contains("~/code/site  (gone)"));
    d.cursor = Row::Folder(0);
    assert!(screen(&d, &sys).contains("d remove"));
}

#[test]
fn it_draws_in_a_small_terminal_without_panicking() {
    let w = world();
    let sys = installed();
    let mut d = dash(&w, &sys);
    d.settings.add("~/code/app", &w.home).unwrap();
    for (cols, rows) in [(20, 5), (80, 24), (1, 1)] {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(cols, rows)).unwrap();
        t.draw(|f| d.draw(f, &sys)).unwrap();
    }
}

#[test]
fn ages_and_common_prefixes() {
    assert_eq!(age(-5), "0s");
    assert_eq!(age(59_000), "59s");
    assert_eq!(age(61_000), "1m");
    assert_eq!(age(3_660_000), "1h 1m");
    assert_eq!(age(90_000_000), "1d 1h");
    assert_eq!(
        common_prefix(&["~/code/app/".into(), "~/code/apple/".into()]),
        "~/code/app"
    );
    assert_eq!(common_prefix(&["~/é1/".into(), "~/é2/".into()]), "~/é");
    assert_eq!(common_prefix(&["abc".into(), "xyz".into()]), "");
    assert_eq!(common_prefix(&[]), "");
}

#[test]
fn random_keys_never_panic_or_leave_the_cursor_on_a_missing_row() {
    // Bounded property test: a fixed pseudo-random walk of 5000 keys.
    let w = world();
    let mut sys = installed();
    sys.sessions = vec![session("ses_a", "a"), session("ses_b", "b")];
    sys.completions = vec!["~/code/app/".into(), "~/code/site/".into()];
    let mut d = dash(&w, &sys);
    let keys = [
        key(KeyCode::Up),
        key(KeyCode::Down),
        key(KeyCode::Tab),
        key(KeyCode::Enter),
        key(KeyCode::Esc),
        key(KeyCode::Backspace),
        key(KeyCode::Left),
        key(KeyCode::Right),
        ch('y'),
        ch('n'),
        ch('d'),
        ch('s'),
        ch('+'),
        ch('-'),
        ch('a'),
        ch('c'),
        ch('/'),
    ];
    let mut seed: u64 = 0x5eed;
    for _ in 0..5000 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let k = keys[(seed >> 33) as usize % keys.len()];
        // Quitting and attaching are the loop's business; carry on.
        let _ = d.key(k, &mut sys);
        assert!(d.rows().contains(&d.cursor), "{:?}", d.cursor);
        assert!(d.settings.limit >= 1 && d.settings.limit <= hosting::MAX_LIMIT);
        let _ = d.lines(&sys);
    }
}
