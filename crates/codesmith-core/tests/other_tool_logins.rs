//! Codex's, OpenCode's and Pi's saved logins are secret-guarded reads
//! (decision 11 of the context import design, D40) where their own
//! variables move them too: `$CODEX_HOME`, `$XDG_DATA_HOME` (and
//! `%LOCALAPPDATA%`) and `$PI_CODING_AGENT_DIR`.
//!
//! The guards read the process's variables, so this binary sets them
//! itself, once, before anything reads them; the folders are temporary
//! and no file in them is opened.

use codesmith_core::permission::{evaluate, secret_guards, Effect, Rule};

#[test]
fn logins_moved_by_their_tools_variables_ask() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = |name: &str| {
        let d = tmp.path().join(name);
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let (codex, xdg, local, pi) = (dir("codex"), dir("xdg"), dir("local"), dir("pi"));
    std::env::set_var("CODEX_HOME", &codex);
    std::env::set_var("XDG_DATA_HOME", &xdg);
    std::env::set_var("LOCALAPPDATA", &local);
    std::env::set_var("PI_CODING_AGENT_DIR", &pi);
    // Behind a blanket allow, as an agent's rules put them.
    let mut rules = vec![Rule::new("read", "*", Effect::Allow)];
    rules.extend(secret_guards());
    let p = |d: &std::path::Path, f: &str| d.join(f).display().to_string();
    for path in [
        p(&codex, "auth.json"),
        p(&codex, "auth.json.bak"),
        p(&xdg, "opencode/auth.json"),
        p(&local, "opencode/auth.json"),
        p(&pi, "auth.json"),
    ] {
        assert_eq!(evaluate("read", &path, &rules), Effect::Ask, "{path}");
    }
    // Their session folders, which context import reads, don't.
    for path in [
        p(&codex, "sessions/2026/11/01/rollout-x.jsonl"),
        p(&xdg, "opencode/opencode.db"),
        p(&pi, "sessions/--work--/s.jsonl"),
    ] {
        assert_eq!(evaluate("read", &path, &rules), Effect::Allow, "{path}");
    }
    // An empty variable adds nothing (and doesn't guard the working folder).
    std::env::set_var("CODEX_HOME", "");
    let mut rules = vec![Rule::new("read", "*", Effect::Allow)];
    rules.extend(secret_guards());
    assert_eq!(evaluate("read", "auth.json", &rules), Effect::Allow);
}
