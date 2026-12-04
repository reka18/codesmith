//! The dashboard's keys over real agents' folders in a temporary data
//! folder, with a service runner that only records (and answers the status
//! question as a service manager would): never the real launchd or
//! systemd.

use super::super::save::tests::{answers, dirs, user, world, World};
use super::*;
use ratatui::crossterm::event::{KeyEventKind, KeyEventState};
use std::sync::Mutex;
use telchar_core::agent_service::{Cmd, Os};
use telchar_core::agents::{Mode as SaveMode, Signing};

/// Records every command; the agents named in `running` run.
#[derive(Default)]
struct Manager {
    cmds: Mutex<Vec<String>>,
    running: Mutex<Vec<String>>,
}

impl Runner for Manager {
    fn run(&self, c: &Cmd) -> Result<String, String> {
        let line = c.join(" ");
        self.cmds.lock().unwrap().push(line.clone());
        let is_status = line.contains("launchctl print") || line.contains("is-active");
        if is_status {
            let r = self.running.lock().unwrap();
            if r.iter().any(|n| {
                line.ends_with(&agent_service::label(n))
                    || line.ends_with(&agent_service::unit_name(n))
            }) {
                return Ok(match Os::here() {
                    Os::Mac => "\tstate = running\n".into(),
                    Os::Linux => "active\n".into(),
                });
            }
            return Err("not running".into());
        }
        Ok(String::new())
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

fn agents_in<'a>(w: &World, m: &'a Manager) -> Agents<'a> {
    Agents {
        root: w.root.clone(),
        places: w.places.clone(),
        runner: m,
        home: w.home.clone(),
        user_dirs: dirs(w),
    }
}

fn saved(w: &World, name: &str) {
    let mut a = answers(w, name);
    a.effort = Some("high".into());
    if name == "keyed" {
        a.signing = Signing::Agent {
            subkey: "0123456789ABCDEF0123456789ABCDEF01234567".into(),
        };
    }
    agents::save(&w.root, &a, SaveMode::New, &user(w)).unwrap();
}

fn text(d: &Dash) -> String {
    d.lines(40)
        .iter()
        .map(|l| {
            l.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn take(m: &Manager) -> Vec<String> {
    std::mem::take(&mut *m.cmds.lock().unwrap())
        .into_iter()
        .filter(|c| !c.contains("launchctl print") && !c.contains("is-active"))
        .collect()
}

fn joined(cmds: Vec<Cmd>) -> Vec<String> {
    cmds.iter().map(|c| c.join(" ")).collect()
}

#[test]
fn rows_show_state_model_folder_and_signing() {
    let w = world();
    let m = Manager::default();
    saved(&w, "keyed");
    saved(&w, "worker");
    // One whose answers can't be read.
    std::fs::create_dir_all(w.root.join("broken")).unwrap();
    std::fs::write(w.root.join("broken/agent.json"), "{").unwrap();
    m.running.lock().unwrap().push("worker".into());
    std::fs::create_dir_all(&w.places.dir).unwrap();
    std::fs::write(w.places.file("worker"), "x").unwrap();
    let sys = agents_in(&w, &m);
    let d = Dash::new(&sys);
    let names: Vec<&str> = d.rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["broken", "keyed", "worker"]);
    let worker = &d.rows[2];
    assert!(worker.running && worker.installed);
    assert_eq!(worker.model, "gateway/model#high");
    assert_eq!(worker.folder, "~/code/app");
    assert_eq!(worker.signing, "unsigned, you sign");
    assert_eq!(
        d.rows[1].signing,
        "0123456789ABCDEF0123456789ABCDEF01234567"
    );
    assert!(!d.rows[1].running && !d.rows[1].installed);
    assert!(d.rows[0].error.is_some());
    let shown = text(&d);
    assert!(
        shown.contains("running") && shown.contains("no service"),
        "{shown}"
    );
    assert!(shown.contains("unsigned, you sign"));
}

#[test]
fn enter_edits_n_makes_one_and_q_quits() {
    let w = world();
    let m = Manager::default();
    saved(&w, "worker");
    let mut sys = agents_in(&w, &m);
    let mut d = Dash::new(&sys);
    assert_eq!(
        d.key(key(KeyCode::Enter), &mut sys),
        Action::Edit("worker".into())
    );
    assert_eq!(d.key(key(KeyCode::Char('n')), &mut sys), Action::New);
    assert_eq!(d.key(key(KeyCode::Char('q')), &mut sys), Action::Quit);
    assert_eq!(d.key(key(KeyCode::Esc), &mut sys), Action::Quit);
    // An agent whose answers can't be read isn't opened.
    std::fs::write(w.root.join("worker/agent.json"), "{").unwrap();
    d.refresh(&sys);
    assert_eq!(d.key(key(KeyCode::Enter), &mut sys), Action::None);
    assert!(d.note.contains("can't be changed"), "{}", d.note);
    // No agents: n still makes one.
    let w2 = world();
    let mut sys2 = agents_in(&w2, &m);
    let mut d2 = Dash::new(&sys2);
    assert!(text(&d2).contains("No agents yet"));
    assert_eq!(d2.key(key(KeyCode::Enter), &mut sys2), Action::None);
    assert_eq!(d2.key(key(KeyCode::Char('n')), &mut sys2), Action::New);
}

#[test]
fn s_starts_and_stops_and_installs_a_missing_service() {
    let w = world();
    let m = Manager::default();
    saved(&w, "worker");
    let mut sys = agents_in(&w, &m);
    let mut d = Dash::new(&sys);
    take(&m);
    // No service yet: s installs it.
    d.key(key(KeyCode::Char('s')), &mut sys);
    assert!(d.note.contains("Started worker"), "{}", d.note);
    assert_eq!(take(&m), joined(w.places.install_cmds("worker")));
    assert!(w.places.file("worker").is_file());
    // Installed and stopped: s starts it.
    d.key(key(KeyCode::Char('s')), &mut sys);
    assert_eq!(take(&m), joined(w.places.start_cmds("worker")));
    // Running: s stops it.
    m.running.lock().unwrap().push("worker".into());
    d.refresh(&sys);
    assert!(d.rows[0].running);
    take(&m);
    d.key(key(KeyCode::Char('s')), &mut sys);
    assert!(d.note.contains("Stopped worker"), "{}", d.note);
    assert_eq!(take(&m), joined(w.places.stop_cmds("worker")));
}

#[test]
fn l_shows_the_log_scrolling_and_esc_comes_back() {
    let w = world();
    let m = Manager::default();
    saved(&w, "worker");
    let log = agents::Layout::new(&w.root, "worker").unwrap().log();
    let lines: String = (0..100).map(|i| format!("log line {i}\n")).collect();
    std::fs::write(&log, lines).unwrap();
    let mut sys = agents_in(&w, &m);
    let mut d = Dash::new(&sys);
    d.page = 10;
    d.key(key(KeyCode::Char('l')), &mut sys);
    let shown = text(&d);
    assert!(shown.contains("worker's log"), "{shown}");
    assert!(
        shown.contains("log line 99") && !shown.contains("log line 10\n"),
        "{shown}"
    );
    d.key(key(KeyCode::PageUp), &mut sys);
    let Mode::Log { scroll, .. } = &d.mode else {
        panic!()
    };
    assert_eq!(*scroll, 10);
    assert!(!text(&d).contains("log line 99"));
    d.key(key(KeyCode::Char('g')), &mut sys);
    assert!(text(&d).contains("log line 0"));
    d.key(key(KeyCode::Char('G')), &mut sys);
    assert!(text(&d).contains("log line 99"));
    // More is logged; r reloads.
    std::fs::write(&log, "fresh line\n").unwrap();
    d.key(key(KeyCode::Char('r')), &mut sys);
    assert!(text(&d).contains("fresh line"));
    d.key(key(KeyCode::Esc), &mut sys);
    assert_eq!(d.mode, Mode::Normal);
    assert_eq!(
        Dash::log_window("a\nb\nc\nd", 1, 2),
        vec!["b".to_string(), "c".to_string()]
    );
    assert!(Dash::log_window("", 5, 2).is_empty());
}

#[test]
fn u_removes_the_service_and_keeps_the_folder_unless_told() {
    let w = world();
    let m = Manager::default();
    saved(&w, "keep");
    saved(&w, "gone");
    let mut sys = agents_in(&w, &m);
    sys.start("keep").unwrap();
    sys.start("gone").unwrap();
    let mut d = Dash::new(&sys);
    // "gone" sorts first. A no changes nothing.
    d.key(key(KeyCode::Char('u')), &mut sys);
    assert!(text(&d).contains("Remove gone?"));
    take(&m);
    d.key(key(KeyCode::Char('n')), &mut sys);
    assert!(take(&m).is_empty());
    assert!(w.places.file("gone").is_file());
    assert!(d.note.contains("wasn't removed"));
    // d: its service and its folder.
    d.key(key(KeyCode::Char('u')), &mut sys);
    d.key(key(KeyCode::Char('d')), &mut sys);
    assert!(d.note.contains("its folder"), "{}", d.note);
    assert!(!w.places.file("gone").exists());
    assert!(!w.root.join("gone").exists());
    let cmds = take(&m);
    assert!(
        cmds.starts_with(&joined(w.places.uninstall_cmds("gone"))),
        "{cmds:?}"
    );
    // y: its service only; the folder stays.
    d.select("keep");
    d.key(key(KeyCode::Char('u')), &mut sys);
    d.key(key(KeyCode::Char('y')), &mut sys);
    assert!(d.note.contains("folder is kept"), "{}", d.note);
    assert!(!w.places.file("keep").exists());
    assert!(w.root.join("keep/agent.json").is_file());
    assert_eq!(d.rows.len(), 1);
    assert!(!d.rows[0].installed);
    // Another key keeps asking.
    d.key(key(KeyCode::Char('u')), &mut sys);
    d.key(key(KeyCode::Char('x')), &mut sys);
    assert_eq!(d.mode, Mode::Remove("keep".into()));
}

#[test]
fn removing_never_follows_a_linked_folder() {
    let w = world();
    let m = Manager::default();
    saved(&w, "real");
    let target = w.base.join("elsewhere");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("precious"), "x").unwrap();
    std::os::unix::fs::symlink(&target, w.root.join("linked")).unwrap();
    let mut sys = agents_in(&w, &m);
    let e = sys.remove("linked", true).unwrap_err();
    assert!(e.contains("isn't a folder"), "{e}");
    assert!(target.join("precious").is_file());
    assert!(sys.remove("../real", true).is_err());
    assert!(w.root.join("real").is_dir());
}
