//! With a real `claude` installed (skipped otherwise): the Claude Code
//! this machine runs registers Telchar's guard hooks for its own tools
//! (D96), so a Claude Code change that drops them is caught. No prompt is
//! sent, so no model call is made, and Claude Code runs with a throwaway
//! home and config folder.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use telchar_ai::claude_agent::{query, which};

#[test]
fn a_real_claude_registers_the_guard_hooks() {
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    env.insert("PATH".into(), std::env::var("PATH").unwrap_or_default());
    if let Ok(p) = std::env::var(telchar_ai::claude_agent::PATH_VAR) {
        env.insert(telchar_ai::claude_agent::PATH_VAR.into(), p);
    }
    let Some(claude) = which(&env) else {
        eprintln!("skipped: no claude installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    env.insert("HOME".into(), dir.path().join("home").display().to_string());
    env.insert(
        "CLAUDE_CONFIG_DIR".into(),
        dir.path().join("claude").display().to_string(),
    );
    let launch = query::Launch {
        executable: claude.clone(),
        env,
        chat: true,
        persist: false,
        own: Some(query::Own {
            read_only: false,
            protected: vec![dir.path().join("hosting.json").display().to_string()],
        }),
        ..Default::default()
    };
    let mut child = Command::new(&claude)
        .args(launch.args())
        .env_clear()
        .envs(launch.environment())
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let line = json!({"type": "control_request", "request_id": "init",
        "request": launch.initialize()});
    writeln!(stdin, "{line}").unwrap();
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                if v["type"] == "control_response" && v["response"]["request_id"] == "init" {
                    let _ = tx.send(v);
                    return;
                }
            }
        }
    });
    let started = Instant::now();
    let reply = rx.recv_timeout(Duration::from_secs(60));
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    let reply = reply
        .unwrap_or_else(|_| panic!("claude gave no start-up answer in {:?}", started.elapsed()));
    assert_eq!(reply["response"]["subtype"], "success", "{reply}");
    assert_eq!(
        reply["response"]["response"]["hooks_applied"], true,
        "this Claude Code did not register Telchar's guard: {}",
        reply["response"]["response"]
    );
}
