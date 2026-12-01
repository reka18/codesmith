//! Auditing a run's sessions: read-only `session` commands never create
//! the database, `debug paths` names it, `session list --children` shows
//! subagent sessions, and `run` leaves the database standing on its own.

use crate::harness::Env;
use crate::model::{Model, Reply, Script, M};
use serde_json::json;
use std::path::Path;

/// The size of the database's write-ahead log, or 0 when there's none.
fn wal_len(db: &Path) -> u64 {
    let mut p = db.as_os_str().to_owned();
    p.push("-wal");
    std::fs::metadata(Path::new(&p))
        .map(|m| m.len())
        .unwrap_or(0)
}

/// A copy of the database file alone (no -wal or -shm beside it).
fn copy_alone(e: &Env, db: &Path) -> std::path::PathBuf {
    let dir = e.root.join("copy");
    std::fs::create_dir_all(&dir).unwrap();
    let to = dir.join("codesmith.db");
    std::fs::copy(db, &to).unwrap();
    to
}

fn ids_in(db: &Path) -> Vec<String> {
    let c = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap();
    let mut s = c.prepare("SELECT id FROM session ORDER BY id").unwrap();
    s.query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<String>>>()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_run_the_database_file_alone_has_the_session() {
    let e = Env::new();
    let m = Model::start(Script::new().titled("Hello").then(
        "answer",
        M::tools().and(M::prompt("hello")),
        Reply::text("Hi."),
    ))
    .await;
    e.config(&m.url, json!({}));
    let out = e.run(&["run", "--format", "json", "hello"]).await;
    out.ok();
    let sid = out.done()["session"].as_str().unwrap().to_string();
    assert_eq!(wal_len(&e.db), 0, "the log was left holding the run");
    let copy = copy_alone(&e, &e.db);
    assert_eq!(ids_in(&copy), [sid]);
}

/// A run whose model refuses the request fails, and still leaves the
/// database whole.
#[tokio::test(flavor = "multi_thread")]
async fn after_a_run_that_fails_the_database_file_alone_has_the_session() {
    let e = Env::new();
    let m = Model::start(Script::new().titled("Hello").then(
        "refuse",
        M::tools().and(M::prompt("hello")),
        Reply::status(400, r#"{"error": {"message": "bad request"}}"#),
    ))
    .await;
    e.config(&m.url, json!({}));
    let out = e.run(&["run", "--format", "json", "hello"]).await;
    assert_eq!(out.code, Some(1), "{}", out.both());
    let done = out.done();
    assert!(done["error"].is_string(), "{done}");
    let sid = done["session"].as_str().unwrap().to_string();
    assert_eq!(wal_len(&e.db), 0, "{}", out.both());
    assert_eq!(ids_in(&copy_alone(&e, &e.db)), [sid]);
}

/// As docs/cli.md says: a run that fails before it sends anything prints
/// no `done` event (so no session id), only the reason on stderr.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_fails_before_it_starts_prints_no_done() {
    let e = Env::new();
    let out = e
        .run(&["run", "--format", "json", "--model", "nope/x", "hello"])
        .await;
    assert_eq!(out.code, Some(1), "{}", out.both());
    assert_eq!(out.stdout, "", "{}", out.both());
    assert!(out.stderr.contains("nope"), "{}", out.both());
}

/// Ctrl-C (SIGINT) in the middle of a reply ends the run through the same
/// path, which empties the log too.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn after_an_interrupted_run_the_database_file_alone_has_the_session() {
    use tokio::io::AsyncBufReadExt;
    let e = Env::new();
    let m = Model::start(Script::new().titled("Hello").then(
        "stall",
        M::tools().and(M::prompt("hello")),
        Reply::text("partial").then_stall(),
    ))
    .await;
    e.config(&m.url, json!({}));
    let mut child = e
        .command(&["run", "--format", "json", "hello"])
        .spawn()
        .unwrap();
    let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let mut seen = Vec::new();
    // The reply has begun: the run is mid-turn, its Ctrl-C handler set.
    let deadline = tokio::time::Instant::now() + crate::harness::TIMEOUT;
    loop {
        let line = tokio::time::timeout_at(deadline, lines.next_line())
            .await
            .expect("no text event")
            .unwrap()
            .expect("stdout closed before any text");
        let partial = line.contains(r#""text":"partial""#);
        seen.push(line);
        if partial {
            break;
        }
    }
    let pid = child.id().unwrap() as i32;
    assert_eq!(unsafe { libc::kill(pid, libc::SIGINT) }, 0);
    while let Some(l) = tokio::time::timeout_at(deadline, lines.next_line())
        .await
        .expect("the run did not exit after Ctrl-C")
        .unwrap()
    {
        seen.push(l);
    }
    let status = tokio::time::timeout_at(deadline, child.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.code(), Some(1), "{seen:?}");
    let done: serde_json::Value = serde_json::from_str(
        seen.iter()
            .rfind(|l| l.contains(r#""type":"done""#))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(done["error"], "interrupted");
    let sid = done["session"].as_str().unwrap().to_string();
    assert_eq!(wal_len(&e.db), 0);
    assert_eq!(ids_in(&copy_alone(&e, &e.db)), [sid]);
}

fn hello_model_script() -> Script {
    Script::new().titled("Hello").always(
        "answer",
        M::tools().and(M::prompt("hello")),
        Reply::text("Hi."),
    )
}

/// Another process with the database open (as an auditor's `sqlite3`, or
/// a second run, would have it) doesn't stop the log being emptied.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_empties_the_log_while_another_process_has_the_database_open() {
    let e = Env::new();
    let m = Model::start(hello_model_script()).await;
    e.config(&m.url, json!({}));
    // This test process is the other one.
    let other = e.store();
    let out = e.run(&["run", "--format", "json", "hello"]).await;
    out.ok();
    let sid = out.done()["session"].as_str().unwrap().to_string();
    assert_eq!(wal_len(&e.db), 0);
    assert!(other.get(&sid).unwrap().is_some());
    assert_eq!(ids_in(&copy_alone(&e, &e.db)), [sid]);
}

/// A reader in the middle of a long read keeps the log from being emptied:
/// the run doesn't wait on it past its bound, and neither fails nor loses
/// anything.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_neither_waits_on_nor_fails_for_a_reader_holding_the_log() {
    let e = Env::new();
    let m = Model::start(hello_model_script()).await;
    e.config(&m.url, json!({}));
    // A first run makes the database, so the reader has one to hold.
    e.run(&["run", "hello"]).await.ok();
    for _ in 0..3 {
        let reader = rusqlite::Connection::open(&e.db).unwrap();
        reader
            .execute_batch("BEGIN; SELECT COUNT(*) FROM session;")
            .unwrap();
        let t = std::time::Instant::now();
        let out = e.run(&["run", "--format", "json", "hello"]).await;
        out.ok();
        // The checkpoint's bound is half a second per lock; a run with
        // the scripted model takes a few seconds at most.
        assert!(
            t.elapsed() < std::time::Duration::from_secs(30),
            "{:?}",
            t.elapsed()
        );
        reader.execute_batch("COMMIT;").unwrap();
        let sid = out.done()["session"].as_str().unwrap().to_string();
        assert!(e.store().get(&sid).unwrap().is_some());
    }
    // With the reader gone, the next run empties it.
    e.run(&["run", "hello"]).await.ok();
    assert_eq!(wal_len(&e.db), 0);
    assert_eq!(ids_in(&copy_alone(&e, &e.db)).len(), 5);
}

/// Regression: an operator auditing a bridge run listed sessions under the
/// wrong data folder; `session list` created an empty database there and
/// said "No sessions.". Commands that only read sessions now create
/// nothing, and say which database isn't there.
#[tokio::test(flavor = "multi_thread")]
async fn reading_a_missing_database_creates_nothing_and_names_it() {
    let e = Env::new();
    let db = e.root.join("run 1/ünï/codesmith.db");
    let named = db.display().to_string();
    let run = |args: &'static [&'static str]| {
        let mut c = e.command(args);
        c.env("CODESMITH_DB", &db);
        async move { crate::harness::finish(c.spawn().unwrap()).await }
    };
    let out = run(&["session", "list", "--all"]).await;
    out.ok();
    assert_eq!(
        out.stdout.trim(),
        format!("No sessions: there's no session database at {named} (set by CODESMITH_DB).")
    );
    let out = run(&["session", "list", "--json"]).await;
    out.ok();
    assert_eq!(out.stdout.trim(), "[]");
    assert!(out.stderr.contains(&named), "{}", out.both());
    let out = run(&["session", "list", "--children", "--archived"]).await;
    out.ok();
    assert!(out.stdout.contains(&named), "{}", out.both());
    for (args, says) in [
        (
            &["session", "export", "ses_x"][..],
            "no session ses_x: there's no session database at",
        ),
        (&["session", "messages"][..], "no session in "),
        (&["session", "diff"][..], "no session in "),
        (&["session", "archive", "ses_x"][..], "no session ses_x:"),
        (&["session", "delete", "ses_x"][..], "no session ses_x:"),
        (&["session", "fork", "ses_x"][..], "no session ses_x:"),
        (&["session", "undo"][..], "no session in "),
        // Regression: these looked the session up through a database they
        // created, then said there was no session.
        (&["bus", "inbox"][..], "no session in "),
        (
            &["generate", "--session", "ses_x", "hi"][..],
            "no session ses_x: there's no session database at",
        ),
    ] {
        let mut c = e.command(args);
        c.env("CODESMITH_DB", &db);
        let out = crate::harness::finish(c.spawn().unwrap()).await;
        assert_eq!(out.code, Some(1), "{args:?}: {}", out.both());
        assert!(
            out.stderr.contains(says) && out.stderr.contains(&named),
            "{args:?}: {}",
            out.both()
        );
        assert!(!db.exists(), "{args:?} created the database");
    }
    let out = run(&["session", "migrate-media"]).await;
    out.ok();
    let out = run(&["stats", "--all", "--json"]).await;
    out.ok();
    let s: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(s["sessions"], 0, "{s:#}");
    assert!(out.stderr.contains(&named), "{}", out.both());
    // Loading config sweeps the goals plugin's storage, which used to open
    // (so create) the database for every command that loads it.
    run(&["debug", "config"]).await.ok();
    run(&["context", "list", "--store", "codesmith", "--all"])
        .await
        .ok();
    let out = run(&["debug", "paths"]).await;
    out.ok();
    assert!(
        out.stdout.contains(&format!(
            "db      {named}  (set by CODESMITH_DB; not created yet)"
        )),
        "{}",
        out.both()
    );
    assert!(!db.exists(), "a read created the database");
    assert!(!e.root.join("run 1").exists(), "a read created its folder");

    // The data folder's database, when CODESMITH_DB isn't set: the same.
    let default = e.data.join("codesmith/codesmith.db");
    for args in [
        &["session", "list"][..],
        &["session", "export", "ses_x"][..],
    ] {
        let mut c = e.command(args);
        c.env_remove("CODESMITH_DB");
        let out = crate::harness::finish(c.spawn().unwrap()).await;
        assert!(
            out.both().contains(&format!(
                "there's no session database at {} (set CODESMITH_DB to read another one",
                default.display()
            )),
            "{}",
            out.both()
        );
    }
    assert!(!default.exists());

    // Importing a session still creates it.
    let mut info = seeded("ses_imported", &e.project, None, 1);
    info.title = Some("Imported".into());
    let export = json!({"info": info, "entries": []});
    let file = e.root.join("export.json");
    std::fs::write(&file, export.to_string()).unwrap();
    let mut c = e.command(&["session", "import", file.to_str().unwrap()]);
    c.env("CODESMITH_DB", &db);
    crate::harness::finish(c.spawn().unwrap()).await.ok();
    assert!(db.exists());
    let out = run(&["session", "list"]).await;
    out.ok();
    assert!(
        out.stdout.contains("ses_imported") && out.stdout.contains("Imported"),
        "{}",
        out.both()
    );
}

/// The database is there but nothing in it is listed: it says which
/// database, and where else to look.
#[tokio::test(flavor = "multi_thread")]
async fn an_empty_database_says_which_and_where_else_to_look() {
    let e = Env::new();
    drop(e.store());
    let named = e.db.display().to_string();
    let out = e.run(&["session", "list"]).await;
    out.ok();
    assert_eq!(
        out.stdout.trim(),
        format!("No sessions for this folder in {named} (--all lists every folder's).")
    );
    let out = e.run(&["session", "list", "--all"]).await;
    assert_eq!(out.stdout.trim(), format!("No sessions in {named}."));
    let out = e
        .run(&["session", "list", "--all", "--archived", "--search", "fix"])
        .await;
    assert_eq!(
        out.stdout.trim(),
        format!("No archived sessions matching \"fix\" in {named}.")
    );
    let out = e.run(&["session", "list", "--json"]).await;
    assert_eq!(out.stdout.trim(), "[]");
    let out = e.run(&["session", "export", "ses_x"]).await;
    assert_eq!(out.code, Some(1));
    assert!(out.stderr.contains("no session ses_x"), "{}", out.both());
    let out = e.run(&["debug", "paths"]).await;
    assert!(
        out.stdout
            .contains(&format!("db      {named}  (set by CODESMITH_DB)\n")),
        "{}",
        out.both()
    );
}

fn seeded(id: &str, dir: &Path, parent: Option<&str>, t: i64) -> codesmith::core::store::Info {
    codesmith::core::store::Info {
        id: id.into(),
        directory: dir.display().to_string(),
        title: Some(format!("Title {id}")),
        agent: "build".into(),
        model: "fake/m".into(),
        parent_id: parent.map(str::to_string),
        created: t,
        updated: t,
        usage: Default::default(),
    }
}

/// `CODESMITH_DB` picks the database every session command reads; an
/// empty one means the data folder's, as an empty `XDG_*` variable does.
#[tokio::test(flavor = "multi_thread")]
async fn codesmith_db_picks_the_database_read() {
    let e = Env::new();
    let a = e.root.join("a.db");
    let b = e.data.join("codesmith/codesmith.db");
    codesmith::core::store::Store::open(&a)
        .unwrap()
        .create(&seeded("ses_in_a", &e.project, None, 1))
        .unwrap();
    codesmith::core::store::Store::open(&b)
        .unwrap()
        .create(&seeded("ses_in_b", &e.project, None, 1))
        .unwrap();
    let list = |db: Option<&str>| {
        let mut c = e.command(&["session", "list", "--all", "--json"]);
        match db {
            Some(v) => c.env("CODESMITH_DB", v),
            None => c.env_remove("CODESMITH_DB"),
        };
        async move {
            let out = crate::harness::finish(c.spawn().unwrap()).await;
            out.ok();
            let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
            v.as_array()
                .unwrap()
                .iter()
                .map(|s| s["id"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(list(Some(a.to_str().unwrap())).await, ["ses_in_a"]);
    assert_eq!(list(None).await, ["ses_in_b"]);
    assert_eq!(list(Some("")).await, ["ses_in_b"]);
    let mut c = e.command(&["debug", "paths"]);
    c.env("CODESMITH_DB", "");
    let out = crate::harness::finish(c.spawn().unwrap()).await;
    assert!(
        out.stdout.contains(&format!(
            "db      {}  (the data folder's; CODESMITH_DB isn't set)",
            b.display()
        )),
        "{}",
        out.both()
    );
    // A relative CODESMITH_DB is relative to the folder the command runs
    // in, and shown in full.
    let mut c = e.command_in(&e.root, &["debug", "paths"]);
    c.env("CODESMITH_DB", "a.db");
    let out = crate::harness::finish(c.spawn().unwrap()).await;
    assert!(
        out.stdout
            .contains(&format!("db      {}  (set by CODESMITH_DB)", a.display())),
        "{}",
        out.both()
    );
}

/// Paths are printed on one line whatever they hold, and a path too long
/// to look at is an error naming it, never "nothing there".
#[tokio::test(flavor = "multi_thread")]
async fn odd_and_very_long_database_paths_are_printed_safely() {
    let e = Env::new();
    let odd = e.root.join("x\x1b]0;title\x07\u{202e}y/codesmith.db");
    let mut c = e.command(&["session", "list"]);
    c.env("CODESMITH_DB", &odd);
    let out = crate::harness::finish(c.spawn().unwrap()).await;
    out.ok();
    assert!(
        !out.stdout.contains('\x1b') && !out.stdout.contains('\u{202e}'),
        "{:?}",
        out.stdout
    );
    assert!(
        out.stdout
            .contains("x\\x1b]0;title\\x07\\u{202e}y/codesmith.db"),
        "{:?}",
        out.stdout
    );
    assert!(!odd.exists());
    let long = e.root.join(format!("{}/codesmith.db", "ü".repeat(2000)));
    let mut c = e.command(&["session", "list", "--all"]);
    c.env("CODESMITH_DB", &long);
    let out = crate::harness::finish(c.spawn().unwrap()).await;
    assert!(
        out.both().contains(&long.display().to_string()),
        "{}",
        out.both()
    );
    // Only the "error:" label's own colour.
    let rest = out.both().replace("\x1b[31merror:\x1b[0m", "");
    assert!(!rest.contains('\x1b'), "{rest:?}");
    assert!(!long.exists());
}

/// `session list --children` lists subagent sessions under the session
/// that started them, nested, also with `--all` and `--archived`; the
/// JSON gives each its `parent_id`.
#[tokio::test(flavor = "multi_thread")]
async fn children_are_listed_under_their_parents() {
    let e = Env::new();
    let other = e.root.join("elsewhere");
    {
        let st = e.store();
        for i in [
            seeded("ses_a", &e.project, None, 10),
            seeded("ses_a1", &e.project, Some("ses_a"), 11),
            seeded("ses_a1x", &e.project, Some("ses_a1"), 12),
            seeded("ses_a2", &e.project, Some("ses_a"), 13),
            seeded("ses_b", &e.project, None, 20),
            seeded("ses_old", &e.project, None, 5),
            seeded("ses_old1", &e.project, Some("ses_old"), 6),
            seeded("ses_far", &other, None, 30),
            seeded("ses_far1", &other, Some("ses_far"), 31),
        ] {
            st.create(&i).unwrap();
        }
        st.archive("ses_old").unwrap();
    }
    let ids = |out: &crate::harness::Out| -> Vec<String> {
        out.stdout
            .lines()
            .map(|l| {
                l.trim_start()
                    .trim_start_matches("└ ")
                    .split("  ")
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect()
    };
    // Without --children, as before: top-level sessions only.
    let out = e.run(&["session", "list"]).await;
    out.ok();
    assert_eq!(ids(&out), ["ses_b", "ses_a"]);
    let out = e.run(&["session", "list", "--children"]).await;
    out.ok();
    assert_eq!(ids(&out), ["ses_b", "ses_a", "ses_a1", "ses_a1x", "ses_a2"]);
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert!(lines[2].starts_with("  └ ses_a1  "), "{}", out.stdout);
    assert!(lines[3].starts_with("    └ ses_a1x  "), "{}", out.stdout);
    assert!(lines[4].starts_with("  └ ses_a2  "), "{}", out.stdout);
    let out = e.run(&["session", "list", "--children", "--all"]).await;
    assert_eq!(
        ids(&out),
        ["ses_far", "ses_far1", "ses_b", "ses_a", "ses_a1", "ses_a1x", "ses_a2"]
    );
    assert!(out.stdout.contains(&other.display().to_string()));
    // Archiving a session takes its subagent sessions with it.
    let out = e
        .run(&["session", "list", "--children", "--archived"])
        .await;
    assert_eq!(ids(&out), ["ses_old", "ses_old1"]);
    let out = e.run(&["session", "list", "--archived"]).await;
    assert_eq!(ids(&out), ["ses_old"]);
    // The title search picks top-level sessions; theirs come along.
    let out = e
        .run(&["session", "list", "--children", "--search", "Title ses_a"])
        .await;
    assert_eq!(ids(&out), ["ses_a", "ses_a1", "ses_a1x", "ses_a2"]);

    let out = e.run(&["session", "list", "--children", "--json"]).await;
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let got: Vec<(&str, Option<&str>)> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), s["parent_id"].as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("ses_b", None),
            ("ses_a", None),
            ("ses_a1", Some("ses_a")),
            ("ses_a1x", Some("ses_a1")),
            ("ses_a2", Some("ses_a")),
        ]
    );
    // Every field a plain listing has, too.
    for k in [
        "directory",
        "title",
        "agent",
        "model",
        "created",
        "updated",
        "usage",
    ] {
        assert!(v[2].get(k).is_some(), "{k}: {}", v[2]);
    }
    // A subagent session whose parent is in another folder names it.
    e.store()
        .create(&seeded("ses_stray", &e.project, Some("ses_far"), 40))
        .unwrap();
    let out = e.run(&["session", "list", "--children"]).await;
    let first = out.stdout.lines().next().unwrap();
    assert!(
        first.starts_with("ses_stray  ") && first.ends_with("(subagent of ses_far)"),
        "{}",
        out.stdout
    );
}

/// A subagent session's own archived mark doesn't take it out of its
/// top-level session's list: the top-level session's mark decides for its
/// whole tree. One whose parent isn't listed is top-level here, so its own
/// mark decides.
#[tokio::test(flavor = "multi_thread")]
async fn archived_children_go_with_their_top_level_session() {
    let e = Env::new();
    let other = e.root.join("elsewhere");
    {
        let st = e.store();
        for i in [
            seeded("ses_p", &e.project, None, 10),
            seeded("ses_p1", &e.project, Some("ses_p"), 11),
            seeded("ses_p1x", &e.project, Some("ses_p1"), 12),
            seeded("ses_p2", &e.project, Some("ses_p"), 13),
            seeded("ses_q", &e.project, None, 20),
            seeded("ses_q1", &e.project, Some("ses_q"), 21),
            seeded("ses_far", &other, None, 30),
            seeded("ses_orph_a", &e.project, Some("ses_far"), 40),
            seeded("ses_orph_b", &e.project, Some("ses_far"), 41),
        ] {
            st.create(&i).unwrap();
        }
        // A child archived under a parent that isn't, and its own child.
        st.archive("ses_p1").unwrap();
        st.archive("ses_p1x").unwrap();
        // A parent archived with a child that isn't.
        st.archive("ses_q").unwrap();
        // A child whose parent is in another folder, archived itself.
        st.archive("ses_orph_a").unwrap();
    }
    let ids = |out: &crate::harness::Out| -> Vec<String> {
        out.ok();
        out.stdout
            .lines()
            .map(|l| {
                l.trim_start()
                    .trim_start_matches("└ ")
                    .split("  ")
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect()
    };
    let out = e.run(&["session", "list", "--children"]).await;
    assert_eq!(
        ids(&out),
        ["ses_orph_b", "ses_p", "ses_p1", "ses_p1x", "ses_p2"],
        "{}",
        out.stdout
    );
    let out = e
        .run(&["session", "list", "--children", "--archived"])
        .await;
    assert_eq!(
        ids(&out),
        ["ses_orph_a", "ses_q", "ses_q1"],
        "{}",
        out.stdout
    );
    let out = e
        .run(&["session", "list", "--children", "--archived", "--all"])
        .await;
    // With --all the far parent is listed, so the strays sit under it and
    // go with its (unarchived) mark, their own marks aside.
    assert_eq!(ids(&out), ["ses_q", "ses_q1"], "{}", out.stdout);
    let out = e.run(&["session", "list", "--children", "--all"]).await;
    assert_eq!(
        ids(&out),
        [
            "ses_far",
            "ses_orph_a",
            "ses_orph_b",
            "ses_p",
            "ses_p1",
            "ses_p1x",
            "ses_p2"
        ],
        "{}",
        out.stdout
    );
    // Without --children, as before: top-level sessions by their own mark.
    assert_eq!(ids(&e.run(&["session", "list"]).await), ["ses_p"]);
    assert_eq!(
        ids(&e.run(&["session", "list", "--archived"]).await),
        ["ses_q"]
    );
    let out = e
        .run(&["session", "list", "--children", "--archived", "--json"])
        .await;
    out.ok();
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let got: Vec<(&str, Option<&str>)> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), s["parent_id"].as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("ses_orph_a", Some("ses_far")),
            ("ses_q", None),
            ("ses_q1", Some("ses_q")),
        ]
    );
}

/// A real subagent run: its session shows under the run's with
/// `--children`, and stays out of the plain list.
#[tokio::test(flavor = "multi_thread")]
async fn a_real_subagent_session_is_listed_under_its_run() {
    let e = Env::new();
    let parent = M::tools()
        .and(M::prompt("look around"))
        .and(M::prompt(codesmith::core::tool::subagent::PREAMBLE).not());
    let child = M::tools().and(M::prompt(codesmith::core::tool::subagent::PREAMBLE));
    let m = Model::start(
        Script::new()
            .titled("Look around")
            .then(
                "delegate",
                parent.clone().and(M::step(0)),
                Reply::call(
                    "subagent",
                    json!({"agent": "explore", "description": "Survey", "prompt": "Survey the project."}),
                ),
            )
            .then("child", child.and(M::step(0)), Reply::text("Nothing much."))
            .then("answer", parent.and(M::step(1)), Reply::text("Done.")),
    )
    .await;
    e.config(&m.url, json!({}));
    let out = e.run(&["run", "--format", "json", "look around"]).await;
    out.ok();
    let sid = out.done()["session"].as_str().unwrap().to_string();
    let plain = e.run(&["session", "list", "--json"]).await;
    let v: serde_json::Value = serde_json::from_str(&plain.stdout).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    let out = e.run(&["session", "list", "--children", "--json"]).await;
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let v = v.as_array().unwrap();
    assert_eq!(v.len(), 2, "{v:?}");
    assert_eq!(v[0]["id"], sid.as_str());
    assert_eq!(v[1]["parent_id"], sid.as_str());
    assert_eq!(v[1]["agent"], "explore");
    let out = e.run(&["session", "list", "--children"]).await;
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{}", out.stdout);
    assert!(
        lines[1].starts_with("  └ ") && lines[1].contains("Survey"),
        "{}",
        out.stdout
    );
    m.assert_done();
}

/// Reading a database another process is writing (a run still going, in
/// the middle of a write) works, and shows what's committed.
#[tokio::test(flavor = "multi_thread")]
async fn reading_works_while_another_process_is_writing() {
    let e = Env::new();
    e.store()
        .create(&seeded("ses_done", &e.project, None, 1))
        .unwrap();
    let writer = rusqlite::Connection::open(&e.db).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
    writer
        .execute(
            "INSERT INTO session (id, directory, agent, model, created, updated) VALUES ('ses_pending', ?1, 'build', 'fake/m', 2, 2)",
            [e.project.display().to_string()],
        )
        .unwrap();
    for _ in 0..3 {
        let out = e.run(&["session", "list", "--all", "--json"]).await;
        out.ok();
        let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        let ids: Vec<&str> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["ses_done"]);
        e.run(&["session", "export", "ses_done"]).await.ok();
    }
    writer.execute_batch("COMMIT;").unwrap();
    let out = e.run(&["session", "list", "--all", "--json"]).await;
    assert!(out.stdout.contains("ses_pending"), "{}", out.both());
}

/// A copy kept read-only (as evidence might be) is still read.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_read_only_copy_is_read() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    e.store()
        .create(&seeded("ses_kept", &e.project, None, 1))
        .unwrap();
    let copy = copy_alone(&e, &e.db);
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o400)).unwrap();
    let mut c = e.command(&["session", "list", "--all"]);
    c.env("CODESMITH_DB", &copy);
    let out = crate::harness::finish(c.spawn().unwrap()).await;
    out.ok();
    assert!(out.stdout.contains("ses_kept"), "{}", out.both());
    let mut c = e.command(&["session", "export", "ses_kept"]);
    c.env("CODESMITH_DB", &copy);
    crate::harness::finish(c.spawn().unwrap()).await.ok();
}
