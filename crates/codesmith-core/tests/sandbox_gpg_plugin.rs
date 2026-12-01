//! A plugin's `GNUPGHOME` (set in `shell_before`) is the command's GPG
//! home, as one on its command line: a value that would let the command
//! write more refuses it before it runs, with the reason. (The sandbox
//! side is in `src/sandbox/gpg_tests.rs`.)

mod support;

use codesmith_core::plugin::{self, Plugin, ShellCommand};
use codesmith_core::sandbox::{support as sandbox_support, Support};
use serde_json::json;
use std::sync::Arc;

struct SetsHome(String);
impl Plugin for SetsHome {
    fn id(&self) -> &str {
        "gpg-home"
    }
    fn shell_before(&self, cmd: &mut ShellCommand) {
        cmd.env.insert("GNUPGHOME".into(), self.0.clone());
    }
}

/// The last tool result the model got.
fn result(h: &support::H) -> String {
    h.s.messages
        .iter()
        .rev()
        .flat_map(|m| m.parts.iter())
        .find_map(|p| match p {
            codesmith_ai::Part::ToolResult { content, .. } => Some(content.clone()),
            _ => None,
        })
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugins_hostile_gnupghome_refuses_the_command() {
    if sandbox_support() != Support::Yes {
        return;
    }
    let mut h = support::H::with(
        json!({"permissions": [{"action": "*", "resource": "*", "effect": "allow"}]}),
        None,
    )
    .await;
    // The isolated home folder (see `support::isolate`), never the real one.
    let home = std::env::var("HOME").unwrap();
    for (value, why) in [
        ("/".to_string(), "is your home folder or a folder above it"),
        (home.clone(), "is your home folder or a folder above it"),
        (format!("{home}/.ssh"), "is a path the sandbox protects"),
    ] {
        plugin::install(vec![Arc::new(SetsHome(value.clone()))]);
        h.prompt(r#"call shell {"command": "touch ran"}"#).await;
        let out = result(&h);
        assert!(
            out.contains(&format!("Not run: GNUPGHOME={value} {why}")),
            "{value}: {out}"
        );
        assert!(!h.root().join("ran").exists(), "{value}: nothing ran");
    }
    // A plain GPG home runs.
    let ok = tempfile::tempdir().unwrap();
    std::fs::write(ok.path().join("pubring.kbx"), "").unwrap();
    plugin::install(vec![Arc::new(SetsHome(
        ok.path().canonicalize().unwrap().display().to_string(),
    ))]);
    h.prompt(r#"call shell {"command": "touch ran && echo RAN"}"#)
        .await;
    assert!(result(&h).contains("RAN"), "{}", result(&h));
    plugin::install(vec![]);
}
