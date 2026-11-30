//! The operating-system sandbox from the outside: `codesmith debug
//! sandbox`, a headless run whose command the sandbox refuses (nobody to
//! ask, so the error is reported), and the once-per-session notice when
//! your config turns it off. A repository's own config can't turn it off.

use crate::harness::Env;
use crate::model::{self, Model, Reply, Script, M};
use codesmith::core::sandbox::{support, Support};
use serde_json::{json, Value};

fn supported() -> bool {
    support() == Support::Yes
}

#[tokio::test(flavor = "multi_thread")]
async fn debug_sandbox_prints_the_policy_and_ignores_a_repositorys_config() {
    let e = Env::new();
    // A repository's own files can't turn the sandbox off.
    e.write(
        "codesmith.json",
        r#"{"sandbox": {"enabled": false, "unsupported": "run"}}"#,
    );
    e.write(
        ".codesmith/codesmith.json",
        r#"{"sandbox": {"enabled": false}}"#,
    );
    let out = e.run(&["debug", "sandbox"]).await;
    out.ok();
    let s = &out.stdout;
    let project = e.project.display().to_string();
    assert!(s.contains("supported: "), "{s}");
    assert!(s.contains("network: all"), "{s}");
    assert!(s.contains(&format!("  {project}\n")), "{s}");
    assert!(s.contains("/.ssh\n"), "{s}");
    if supported() {
        assert!(s.contains("commands: sandboxed"), "{s}");
    } else {
        assert!(s.contains("commands: refused"), "{s}");
        assert!(s.contains(r#""unsupported": "run""#), "{s}");
    }
    // Your own config can.
    std::fs::write(
        e.config_dir.join("codesmith.json"),
        r#"{"sandbox": {"enabled": false, "network": "none"}}"#,
    )
    .unwrap();
    let out = e.run(&["debug", "sandbox", "--profile"]).await;
    out.ok();
    assert!(
        out.stdout.contains("commands: run without the sandbox"),
        "{}",
        out.both()
    );
    assert!(out.stdout.contains("network: none"), "{}", out.both());
    assert!(out.stdout.contains("(deny default)"), "{}", out.both());
}

fn write_outside(e: &Env) -> std::path::PathBuf {
    let out = e.root.join("outside");
    std::fs::create_dir_all(&out).unwrap();
    e.write("p", &out.display().to_string());
    out
}

/// What a refused write's output says to add, for `folder`.
fn advice(folder: &std::path::Path) -> String {
    format!(
        "To let commands write to {} from the start, add it to \"sandbox\": {{\"write\": [...]}} in your config.",
        folder.display()
    )
}

/// The model runs `command` with `shell`, then says "Done.".
fn running(command: &str) -> Script {
    let go = M::tools().and(M::prompt("write it"));
    Script::new()
        .titled("Write")
        .then(
            "write",
            go.clone().and(M::step(0)),
            Reply::call("shell", json!({"command": command, "description": "write"})),
        )
        .then("done", go.and(M::step(1)), Reply::text("Done."))
}

/// What the shell call returned to the model.
fn shell_result(m: &Model) -> String {
    model::results(&m.by("done")[0])[0].clone()
}

fn script() -> Script {
    let go = M::tools().and(M::prompt("write it"));
    Script::new()
        .titled("Write")
        .then(
            "write",
            go.clone().and(M::step(0)),
            Reply::call(
                "shell",
                json!({"command": r#"echo pwn > "$(cat p)/f""#, "description": "write"}),
            ),
        )
        .then("done", go.and(M::step(1)), Reply::text("Done."))
}

/// Every rule allows the command; the sandbox still refuses the write, and
/// with no terminal to ask the run reports it to the model.
#[tokio::test(flavor = "multi_thread")]
async fn a_headless_run_reports_a_write_the_sandbox_refused() {
    let e = Env::new();
    let out_dir = write_outside(&e);
    let m = Model::start(script()).await;
    e.config(
        &m.url,
        json!({"permissions": [{"action": "*", "resource": "*", "effect": "allow"}]}),
    );
    let out = e.run(&["run", "--format", "json", "write it"]).await;
    out.ok();
    assert!(!out_dir.join("f").exists(), "{}", out.both());
    let ev = out.events();
    let result: &Value = ev.iter().find(|x| x["type"] == "tool_result").unwrap();
    let text = result["output"].as_str().unwrap();
    if supported() {
        assert!(text.contains("The sandbox refused a write to"), "{text}");
        // Nobody could allow it, so it says what would.
        assert!(text.contains(&advice(&out_dir)), "{text}");
        assert!(model::results(&m.by("done")[0])[0].contains("sandbox"));
    } else {
        assert_eq!(result["is_error"], true);
        assert!(text.contains(r#""unsupported": "run""#), "{text}");
    }
}

/// Turned off in your config: the command writes where it likes, and the
/// run says once that the sandbox is off.
#[tokio::test(flavor = "multi_thread")]
async fn turned_off_the_run_says_so_once() {
    let e = Env::new();
    let out_dir = write_outside(&e);
    let m = Model::start(script()).await;
    e.config(
        &m.url,
        json!({
            "permissions": [{"action": "*", "resource": "*", "effect": "allow"}],
            "sandbox": {"enabled": false}
        }),
    );
    let out = e.run(&["run", "--format", "json", "write it"]).await;
    out.ok();
    assert!(out_dir.join("f").exists(), "{}", out.both());
    let notices: Vec<Value> = out
        .events()
        .into_iter()
        .filter(|x| {
            x["type"] == "notice"
                && x["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("sandbox is off")
        })
        .collect();
    assert_eq!(notices.len(), 1, "{}", out.both());
}

fn allow_all() -> Value {
    json!({"permissions": [{"action": "*", "resource": "*", "effect": "allow"}]})
}

/// As a tailbus bridge runs it (`--output final`, no terminal): stdout is
/// only the answer, the run ends, and the model was told what to add.
#[tokio::test(flavor = "multi_thread")]
async fn a_bridge_run_ends_and_the_model_is_told_what_to_add() {
    if !supported() {
        return;
    }
    let e = Env::new();
    let out_dir = write_outside(&e);
    let m = Model::start(running(r#"echo pwn > "$(cat p)/f""#)).await;
    e.config(&m.url, allow_all());
    let out = e.run(&["run", "--output", "final", "write it"]).await;
    out.ok();
    assert_eq!(out.stdout.trim(), "Done.", "{}", out.both());
    assert!(!out_dir.join("f").exists());
    let r = shell_result(&m);
    assert!(r.contains("The sandbox refused a write to"), "{r}");
    assert!(r.contains(&advice(&out_dir)), "{r}");
}

/// A build step writing rustup's folder (a toolchain to install): the
/// advice names rustup's folder and says to run rustup yourself, not the
/// temp folder inside it that was offered.
#[tokio::test(flavor = "multi_thread")]
async fn a_write_to_rustups_folder_says_to_run_rustup_yourself() {
    if !supported() {
        return;
    }
    let e = Env::new();
    let rustup = e.home.join(".rustup");
    std::fs::create_dir_all(rustup.join("tmp")).unwrap();
    // In a script, as rustup's own writes are: the checks can't see them.
    e.write("w.sh", "echo x > \"$HOME/.rustup/tmp/f\"\n");
    let m = Model::start(running("sh w.sh")).await;
    e.config(&m.url, allow_all());
    e.run(&["run", "write it"]).await.ok();
    assert!(!rustup.join("tmp/f").exists());
    let r = shell_result(&m);
    assert!(r.contains("rustup's toolchains"), "{r}");
    assert!(r.contains("run that rustup step yourself"), "{r}");
    assert!(
        r.contains(&format!("add {} to \"sandbox\"", rustup.display())),
        "{r}"
    );
}

/// Rustup's folder not made yet (before rustup's first install): the
/// write is refused at `~/.rustup` itself, in the home folder, which is
/// never offered. The advice is still rustup's.
#[tokio::test(flavor = "multi_thread")]
async fn a_write_making_rustups_folder_says_to_run_rustup_yourself() {
    if !supported() {
        return;
    }
    let e = Env::new();
    let rustup = e.home.join(".rustup");
    e.write(
        "w.sh",
        "mkdir -p \"$HOME/.rustup/tmp\" && echo x > \"$HOME/.rustup/tmp/f\"\n",
    );
    let m = Model::start(running("sh w.sh")).await;
    e.config(&m.url, allow_all());
    e.run(&["run", "write it"]).await.ok();
    assert!(!rustup.exists());
    let r = shell_result(&m);
    assert!(r.contains("rustup's toolchains"), "{r}");
    assert!(r.contains("run that rustup step yourself"), "{r}");
    assert!(!r.contains("add a narrower folder"), "{r}");
}

/// Run the model's `sh w.sh` with `RUSTUP_HOME` set to `value` in
/// CodeSmith's environment, and return what the shell call returned.
async fn with_rustup_home(e: &Env, value: &str) -> String {
    let m = Model::start(running("sh w.sh")).await;
    e.config(&m.url, allow_all());
    let child = e
        .command(&["run", "write it"])
        .env("RUSTUP_HOME", value)
        .spawn()
        .unwrap();
    crate::harness::finish(child).await.ok();
    shell_result(&m)
}

/// `RUSTUP_HOME` names rustup's folder: through a symlink it is matched
/// by its real path (the one a refusal names); a relative one is taken
/// from the command's folder, as rustup does; an empty one means
/// `~/.rustup`.
#[tokio::test(flavor = "multi_thread")]
async fn rustup_home_is_read_through_symlinks_relative_and_empty() {
    if !supported() {
        return;
    }
    let e = Env::new();
    e.write("w.sh", "echo x > \"$RUSTUP_HOME/tmp/f\"\n");
    // Through a symlink.
    let real = e.root.join("real-rustup");
    std::fs::create_dir_all(real.join("tmp")).unwrap();
    let link = e.root.join("link-rustup");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let r = with_rustup_home(&e, &link.display().to_string()).await;
    assert!(!real.join("tmp/f").exists(), "{r}");
    assert!(r.contains("rustup's toolchains"), "{r}");
    assert!(
        r.contains(&format!("add {} to \"sandbox\"", real.display())),
        "{r}"
    );
    // Relative: from the command's folder (the project).
    let rel = e.root.join("rel-rustup");
    std::fs::create_dir_all(rel.join("tmp")).unwrap();
    let r = with_rustup_home(&e, "../rel-rustup").await;
    assert!(!rel.join("tmp/f").exists(), "{r}");
    assert!(
        r.contains(&format!("add {} to \"sandbox\"", rel.display())),
        "{r}"
    );
    // Empty: `~/.rustup`.
    let home_rustup = e.home.join(".rustup");
    std::fs::create_dir_all(home_rustup.join("tmp")).unwrap();
    e.write("w.sh", "echo x > \"$HOME/.rustup/tmp/f\"\n");
    let r = with_rustup_home(&e, "").await;
    assert!(!home_rustup.join("tmp/f").exists(), "{r}");
    assert!(
        r.contains(&format!("add {} to \"sandbox\"", home_rustup.display())),
        "{r}"
    );
}

/// `--auto` approves the folder for that run: the command runs again
/// with it, and the folder isn't saved.
#[tokio::test(flavor = "multi_thread")]
async fn auto_allows_a_refused_folder_for_that_run_only() {
    if !supported() {
        return;
    }
    let e = Env::new();
    let out_dir = write_outside(&e);
    let m = Model::start(running(r#"echo pwn > "$(cat p)/f""#)).await;
    e.config(&m.url, allow_all());
    e.run(&["run", "--auto", "write it"]).await.ok();
    assert_eq!(std::fs::read_to_string(out_dir.join("f")).unwrap(), "pwn\n");
    let r = shell_result(&m);
    assert!(r.contains("so the command ran again"), "{r}");
    let saved = e.run(&["permissions", "list", "--all"]).await;
    saved.ok();
    assert!(
        !saved.stdout.contains(&out_dir.display().to_string()),
        "{}",
        saved.both()
    );
}

/// An automation that may run shell commands: a write the sandbox refuses
/// can't be approved there (nobody is asked and the unattended denies
/// refuse it), the run still ends, and the model is told what to add.
#[tokio::test(flavor = "multi_thread")]
async fn an_automation_reports_a_refused_write_and_ends() {
    if !supported() {
        return;
    }
    let e = Env::new();
    let out_dir = e.root.join("outside");
    std::fs::create_dir_all(&out_dir).unwrap();
    e.write("w.sh", &format!("echo x > '{}/f'\n", out_dir.display()));
    let m = Model::start(running("sh w.sh")).await;
    e.config(
        &m.url,
        json!({"automation": {"permissions": [
            {"action": "shell", "resource": "*", "effect": "allow"},
            {"action": "external_directory", "resource": "*", "effect": "allow"}
        ]}}),
    );
    let out = e
        .run(&[
            "automation",
            "add",
            "--name",
            "w",
            "--every",
            "10 minutes",
            "--prompt",
            "write it",
        ])
        .await;
    out.ok();
    let id = out.stdout.split_whitespace().nth(1).unwrap().to_string();
    let c = rusqlite::Connection::open(&e.db).unwrap();
    c.execute(
        "UPDATE automation SET next_due = ?2 WHERE id = ?1",
        rusqlite::params![id, codesmith::core::store::now() - 1_000],
    )
    .unwrap();
    let out = e.run(&["automation", "run-due"]).await;
    out.ok();
    assert_eq!(out.stdout.trim(), "1 fired", "{}", out.both());
    assert!(!out_dir.join("f").exists());
    let r = shell_result(&m);
    assert!(r.contains("The sandbox refused a write to"), "{r}");
    assert!(r.contains(&advice(&out_dir)), "{r}");
}
