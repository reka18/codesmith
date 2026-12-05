//! `telchar headless`'s glue: which MCP secrets can be copied, and the
//! no-terminal error's exit code. (The no-terminal run itself is an e2e
//! test.)

use super::*;
use serde_json::json;

#[test]
fn mcp_secrets_can_be_copied_only_when_each_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let cfg = home.join(".config/telchar");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(home.join("token.txt"), "t").unwrap();
    std::fs::write(cfg.join("rel.txt"), "r").unwrap();
    let user = UserSetup {
        mcp: serde_json::from_value(json!({
            "env": {"headers": {"A": "{env:SET_VAR}"}},
            "unset": {"headers": {"A": "{env:UNSET_VAR}"}},
            "home": {"environment": {"K": "{file:~/token.txt}"}},
            "rel": {"environment": {"K": "{file:rel.txt}"}},
            "missing": {"environment": {"K": "{file:~/nope.txt}"}},
            "plain": {"command": ["x"]}
        }))
        .unwrap(),
        ..Default::default()
    };
    let env = |k: &str| (k == "SET_VAR").then(|| "v".to_string());
    for ok in ["env", "home", "rel", "plain"] {
        secrets_ok(&user, ok, &env, &home, &cfg).unwrap();
    }
    let e = secrets_ok(&user, "unset", &env, &home, &cfg).unwrap_err();
    assert!(e.contains("$UNSET_VAR isn't set"), "{e}");
    let e = secrets_ok(&user, "missing", &env, &home, &cfg).unwrap_err();
    assert!(e.contains("nope.txt"), "{e}");
    assert!(secrets_ok(&user, "nobody", &env, &home, &cfg).is_err());
}

#[test]
fn no_terminal_is_its_own_error_with_exit_code_two() {
    let e: anyhow::Error = NoTerminal.into();
    assert!(e.is::<NoTerminal>());
    assert!(e.to_string().contains("run it from one"));
    assert_eq!(NO_TERMINAL_CODE, 2);
}

#[test]
fn the_help_names_the_agent_argument() {
    let h = crate::cli::help(&["headless"]);
    assert!(h.contains("NAME"), "{h}");
    assert!(h.contains("dashboard"), "{h}");
}
