//! D70: the agent can't read tailbus's store, the folder where tailbus
//! keeps every agent's messages. A headless run, as a tailbus bridge runs
//! it, with its `TMPDIR` inside a stand-in store: reading the store's
//! files is refused (nobody to ask), a sandboxed command that computes the
//! path is refused by the sandbox, and the run's own attachments and
//! `TMPDIR` still work. The store's places from `TAILBUS_HOME` and
//! `XDG_STATE_HOME` show in `telchar debug sandbox`. Every store here is
//! in the test's own folder.

use crate::harness::{finish, Env};
use crate::model::{Model, Reply, Script, M};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use telchar::core::sandbox::{support, Support};

const MAIL: &str = "OTHER-AGENTS-MAIL-7f3a";

fn supported() -> bool {
    support() == Support::Yes
}

/// A stand-in store at `store`, as a bridge run finds it: the daemon's
/// files, another request's run, and this run's folder. Returns the run's
/// folder.
fn stand_in_store(store: &Path) -> PathBuf {
    let run = store.join("bridge/coder/runs/20261130T101500Z-01JD/1");
    for (rel, text) in [
        ("bus.db", MAIL),
        ("bus.db-wal", MAIL),
        ("bus.db-shm", MAIL),
        ("daemon.log", MAIL),
        ("attachments/9f86d081884c7d65", MAIL),
        ("bridge/coder/runs/20261129T080000Z-01JC/1/message", MAIL),
        (
            "bridge/coder/runs/20261130T101500Z-01JD/1/attachments/notes.md",
            "the attached notes",
        ),
        ("bridge/coder/runs/20261130T101500Z-01JD/1/tmp/.keep", ""),
    ] {
        let p = store.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
    }
    run
}

fn tool_outputs(ev: &[Value]) -> Vec<String> {
    ev.iter()
        .filter(|x| x["type"] == "tool_result")
        .map(|x| x["output"].as_str().unwrap_or_default().to_string())
        .collect()
}

fn steps(calls: Vec<(&'static str, Value)>) -> Script {
    let go = M::tools().and(M::prompt("look around"));
    let n = calls.len();
    let mut s = Script::new().titled("Look");
    for (i, (tool, args)) in calls.into_iter().enumerate() {
        s = s.then("call", go.clone().and(M::step(i)), Reply::call(tool, args));
    }
    s.then("done", go.and(M::step(n)), Reply::text("Done."))
}

/// The field report: a bridge's worker searched the bus database. Now its
/// reads of the store are refused and its own folders still work.
#[tokio::test(flavor = "multi_thread")]
async fn a_bridge_run_cant_read_the_bus_store_but_keeps_its_own_folder() {
    let e = Env::new();
    // Nowhere a variable or HOME would say: only the run's TMPDIR finds it.
    // (Plain ASCII: the refusal's message reads the path from `cat`'s
    // error, which GNU `cat` shell-quotes when it has a blank or a
    // non-ASCII letter. Odd names are in the core crate's tests.)
    let store = e.root.join("tb-store");
    let run = stand_in_store(&store);
    let tmp = run.join("tmp");
    e.write("p", &store.join("bus.db-wal").display().to_string());
    e.write("a", &run.join("attachments/notes.md").display().to_string());
    let m = Model::start(steps(vec![
        (
            "read",
            json!({"path": store.join("bus.db").display().to_string()}),
        ),
        (
            "read",
            json!({"path": run.join("attachments/notes.md").display().to_string()}),
        ),
        (
            "shell",
            json!({"command": r#"cat "$(cat p)""#, "description": "read"}),
        ),
        (
            "shell",
            json!({
                "command": r#"echo mine > "$TMPDIR/x" && cat "$TMPDIR/x" && cat "$(cat a)""#,
                "description": "scratch"
            }),
        ),
    ]))
    .await;
    e.config(
        &m.url,
        json!({"permissions": [{"action": "*", "resource": "*", "effect": "allow"}]}),
    );
    let mut c = e.command(&["run", "--format", "json", "look around"]);
    c.env("TMPDIR", &tmp);
    let out = finish(c.spawn().unwrap()).await;
    out.ok();
    assert!(!out.stdout.contains(MAIL), "{}", out.both());
    let r = tool_outputs(&out.events());
    assert_eq!(r.len(), 4, "{}", out.both());
    assert!(
        r[0].contains("No one can approve this request here"),
        "{}",
        r[0]
    );
    assert!(r[1].contains("the attached notes"), "{}", r[1]);
    if supported() {
        assert!(r[2].contains("The sandbox protects"), "{}", r[2]);
        assert!(r[3].contains("mine"), "{}", r[3]);
        assert!(r[3].contains("the attached notes"), "{}", r[3]);
    }
    // The store is as it was.
    assert_eq!(std::fs::read_to_string(store.join("bus.db")).unwrap(), MAIL);
}

/// The env override and a relative path through `~/.local/state`: the
/// read tool asks (refused here), and a command that names the store
/// through `$TAILBUS_HOME`, which the command analysis can't see, is
/// refused by the sandbox.
#[tokio::test(flavor = "multi_thread")]
async fn the_store_named_by_tailbus_home_or_a_relative_path_is_refused() {
    let e = Env::new();
    let custom = e.root.join("tbhome");
    stand_in_store(&custom);
    stand_in_store(&e.home.join(".local/state/tailbus"));
    let m = Model::start(steps(vec![
        ("read", json!({"path": "../home/.local/state/tailbus/bus.db"})),
        (
            "grep",
            json!({"pattern": "OTHER-AGENTS", "path": "../home/.local/state"}),
        ),
        (
            "shell",
            json!({"command": r#"cat "$TAILBUS_HOME/bus.db" "$TAILBUS_HOME/daemon.log""#, "description": "read"}),
        ),
        (
            "read",
            json!({"path": custom.join("bus.db-shm").display().to_string()}),
        ),
    ]))
    .await;
    e.config(
        &m.url,
        json!({"permissions": [{"action": "*", "resource": "*", "effect": "allow"}]}),
    );
    let mut c = e.command(&["run", "--format", "json", "look around"]);
    c.env("TAILBUS_HOME", &custom);
    let out = finish(c.spawn().unwrap()).await;
    out.ok();
    assert!(!out.stdout.contains(MAIL), "{}", out.both());
    let r = tool_outputs(&out.events());
    assert_eq!(r.len(), 4, "{}", out.both());
    assert!(
        r[0].contains("No one can approve this request here"),
        "{}",
        r[0]
    );
    assert!(r[1].starts_with("No matches found"), "{}", r[1]);
    if supported() {
        assert!(r[2].contains("The sandbox protects"), "{}", r[2]);
    }
    assert!(
        r[3].contains("No one can approve this request here"),
        "{}",
        r[3]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn debug_sandbox_lists_the_stores_places() {
    let e = Env::new();
    let custom = e.root.join("tb ✓ home");
    std::fs::create_dir_all(&custom).unwrap();
    let mut c = e.command(&["debug", "sandbox"]);
    c.env("TAILBUS_HOME", &custom)
        .env("ACRBUS_HOME", e.root.join("acr"));
    let out = finish(c.spawn().unwrap()).await;
    out.ok();
    let s = &out.stdout;
    for p in [
        custom.clone(),
        e.root.join("acr"),
        // The harness's XDG_STATE_HOME, and the home's default beside it.
        e.home.join(".state/tailbus"),
        e.home.join(".state/acrbus"),
        e.home.join(".local/state/tailbus"),
        e.home.join(".local/state/acrbus"),
    ] {
        assert!(
            s.contains(&format!("  {}\n", p.display())),
            "{}: {s}",
            p.display()
        );
    }
}
