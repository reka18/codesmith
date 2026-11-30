//! `codesmith context stores|list|show|import` (D40): a CodeSmith session
//! made by `run`, previewed and imported into a new session (and into a
//! named one) in last-N and full modes, then a prompt whose request holds
//! the import as one user message, never in the system prompt. Summary
//! mode says it isn't built; `--dry-run` writes nothing.

use crate::harness::*;
use crate::model::*;
use serde_json::{json, Value};

/// A session with two turns, one mentioning a secret-shaped value; its id.
async fn source(e: &Env, m: &Model) -> String {
    e.config(&m.url, json!({}));
    e.run(&["run", "first: the login check is broken"])
        .await
        .ok();
    let id = e.store().list(None, false).unwrap()[0].id.clone();
    e.run(&[
        "run",
        "--session",
        &id,
        "second: DB_PASSWORD=hunter2-not-real",
    ])
    .await
    .ok();
    id
}

fn script() -> Script {
    Script::new()
        .titled("Login fix")
        .always(
            "first",
            M::tools().and(M::prompt("first:")),
            Reply::text("It trims twice."),
        )
        .always(
            "second",
            M::tools().and(M::prompt("second:")),
            Reply::text("Noted."),
        )
        .always(
            "next",
            M::tools().and(M::prompt("next")),
            Reply::text("Carrying on."),
        )
}

fn new_session(out: &Out) -> String {
    out.stdout
        .split("into session ")
        .nth(1)
        .and_then(|s| s.split(',').next())
        .unwrap_or_else(|| panic!("no session id:\n{}", out.both()))
        .to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn context_import_last_and_full_then_a_prompt() {
    let e = Env::new();
    let m = Model::start(script()).await;
    let src = source(&e, &m).await;

    let stores = e.run(&["context", "stores", "--json"]).await;
    stores.ok();
    let v: Value = serde_json::from_str(&stores.stdout).unwrap();
    assert_eq!(v[0]["id"], "codesmith");
    assert_eq!(v[0]["found"], true);
    assert_eq!(v[0]["sessions"], 1);
    assert_eq!(v[0]["here"], 1);

    let list = e.run(&["context", "list"]).await;
    list.ok();
    assert!(
        list.stdout.contains(&format!("codesmith:{src}")),
        "{}",
        list.both()
    );

    let show = e.run(&["context", "show", "codesmith:latest"]).await;
    show.ok();
    assert!(show.stdout.contains("turns     2"), "{}", show.both());
    assert!(
        show.stdout.contains("1 password or secret value"),
        "{}",
        show.both()
    );
    assert!(show
        .stdout
        .contains("--mode summary          not built yet"));
    assert!(!show.stdout.contains("hunter2"), "{}", show.both());

    // Summary mode is refused, clearly, before anything is read.
    let s = e
        .run(&["context", "import", "codesmith:latest", "--mode", "summary"])
        .await;
    assert_eq!(s.code, Some(1), "{}", s.both());
    assert!(
        s.stderr.contains("summary mode isn't built yet"),
        "{}",
        s.both()
    );

    // A dry run prints the text and writes nothing.
    let before = e.store().list(None, false).unwrap().len();
    let dry = e
        .run(&[
            "context",
            "import",
            &format!("codesmith:{src}"),
            "--dry-run",
        ])
        .await;
    dry.ok();
    assert!(
        dry.stdout
            .starts_with("<imported-context store=\"CodeSmith\""),
        "{}",
        dry.both()
    );
    assert!(dry.stdout.contains("DB_PASSWORD=[redacted:secret]"));
    assert_eq!(e.store().list(None, false).unwrap().len(), before);

    // Last 1: a new session holding one import record.
    let out = e
        .run(&["context", "import", "codesmith:latest", "--turns", "1"])
        .await;
    out.ok();
    let id = new_session(&out);
    assert_ne!(id, src);
    assert!(
        out.stdout.contains("the last 1 of 2 turns"),
        "{}",
        out.both()
    );
    let kinds = e.record_kinds(&id);
    assert_eq!(
        kinds.iter().filter(|k| *k == "import").count(),
        1,
        "{kinds:?}"
    );
    let history = e.history(&id);
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["role"], "user");

    // The next prompt sends it as user data, never as the system prompt.
    e.run(&["run", "--session", &id, "next step"]).await.ok();
    let req = m.by("next").pop().unwrap();
    let msgs = messages(&req);
    let holding: Vec<&Value> = msgs
        .iter()
        .filter(|m| content(m).contains("<imported-context"))
        .collect();
    assert_eq!(holding.len(), 1, "{msgs:#?}");
    assert_eq!(holding[0]["role"], "user");
    assert!(content(holding[0]).contains("second: DB_PASSWORD=[redacted:secret]"));
    assert!(
        !content(holding[0]).contains("first: the login"),
        "last 1 only"
    );
    assert!(!system(&req).contains("imported-context"));
    assert!(!req.to_string().contains("hunter2"));

    // Full, into a named session: no new session.
    let count = e.store().list(None, false).unwrap().len();
    let out = e
        .run(&[
            "context",
            "import",
            &format!("codesmith:{src}"),
            "--mode",
            "full",
            "--session",
            &id,
        ])
        .await;
    out.ok();
    assert_eq!(new_session(&out), id);
    assert!(out.stdout.contains("all 2 turns"), "{}", out.both());
    assert_eq!(e.store().list(None, false).unwrap().len(), count);
    let kinds = e.record_kinds(&id);
    assert_eq!(
        kinds.iter().filter(|k| *k == "import").count(),
        2,
        "{kinds:?}"
    );

    // `session undo` removes the latest import alone.
    let undo = e.run(&["session", "undo", &id]).await;
    undo.ok();
    let texts: Vec<String> = user_texts(&e.history(&id));
    assert_eq!(
        texts
            .iter()
            .filter(|t| t.starts_with("<imported-context"))
            .count(),
        1,
        "{texts:?}"
    );
    assert!(texts.iter().any(|t| t == "next step"));
}

#[tokio::test(flavor = "multi_thread")]
async fn context_import_from_an_export_file_and_bad_specs() {
    let e = Env::new();
    let m = Model::start(script()).await;
    let src = source(&e, &m).await;
    let exported = e.run(&["session", "export", &src]).await;
    exported.ok();
    // The detector applies to `session export` too.
    assert!(!exported.stdout.contains("hunter2"), "{}", exported.stdout);
    assert!(exported.stdout.contains("DB_PASSWORD=[redacted:secret]"));
    std::fs::write(e.path("s.json"), &exported.stdout).unwrap();
    let out = e
        .run(&["context", "import", "--file", "s.json", "--mode", "full"])
        .await;
    out.ok();
    let id = new_session(&out);
    assert!(e.record_kinds(&id).contains(&"import".to_string()));

    for (args, says) in [
        (
            vec!["context", "import", "no-such-tool:latest"],
            "no context store",
        ),
        (
            vec!["context", "import", "claude-code:latest"],
            "Claude Code isn't on this machine",
        ),
        (
            vec!["context", "import", "codesmith:nope"],
            "no session nope",
        ),
        (vec!["context", "import"], "name a session"),
        (
            vec![
                "context",
                "import",
                "codesmith:latest",
                "--mode",
                "full",
                "--turns",
                "3",
            ],
            "--turns is for --mode last",
        ),
        (
            vec![
                "context",
                "import",
                "codesmith:latest",
                "--session",
                "ses_missing",
            ],
            "no session ses_missing",
        ),
    ] {
        let out = e.run(&args).await;
        assert_eq!(out.code, Some(1), "{args:?}: {}", out.both());
        assert!(out.stderr.contains(says), "{args:?}: {}", out.both());
        assert!(!out.stderr.contains("panicked"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn context_stores_without_a_database() {
    let e = Env::new();
    let out = e.run(&["context", "stores"]).await;
    out.ok();
    assert!(out.stdout.contains("not found"), "{}", out.both());
    let out = e.run(&["context", "import", "codesmith:latest"]).await;
    assert_eq!(out.code, Some(1));
    // (An import opens this CodeSmith's own database, so it exists then.)
    assert!(
        out.stderr.contains("no session for this folder"),
        "{}",
        out.both()
    );
}
