//! `telchar attach` and the host's tmux (D92), with a real tmux: the one
//! in `TELCHAR_TEST_TMUX`, else one on `PATH` (skipped with none).

use crate::harness::Env;
use std::path::PathBuf;

fn test_tmux() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("TELCHAR_TEST_TMUX") {
        return Some(PathBuf::from(p));
    }
    std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join("tmux"))
            .find(|c| c.is_file())
    })
}

/// A world whose host uses `tmux` in its own short folder.
fn host_env(e: &Env, tmux: &std::path::Path, dir: &std::path::Path) -> Vec<(String, String)> {
    let mut v = e.vars();
    v.push(("TELCHAR_TMUX".into(), tmux.display().to_string()));
    v.push(("TELCHAR_HOST_DIR".into(), dir.display().to_string()));
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn attach_says_when_nothing_runs_and_lists_what_does() {
    let Some(tmux) = test_tmux() else { return };
    let e = Env::new();
    let short = tempfile::tempdir_in("/tmp").unwrap();
    let hostdir = short.path().join("h");
    let vars = host_env(&e, &tmux, &hostdir);
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_telchar"))
            .args(args)
            .current_dir(&e.project)
            .env_clear()
            .envs(vars.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let out = run(&["attach"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("No background sessions are running"));
    // Start one on the host's socket, as the host does.
    let t = telchar::core::host::Tmux::in_dir(tmux.clone(), &hostdir).unwrap();
    let ui = short.path().join("ui.sh");
    std::fs::write(&ui, "#!/bin/sh\nexec sleep 60\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&ui, std::fs::Permissions::from_mode(0o755)).unwrap();
    t.start("ses_test1", &e.project, &ui, &[]).unwrap();
    // No terminal: the list, and no prompt.
    let out = run(&["attach"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("Background sessions:") && stdout.contains("ses_test1"),
        "{stdout}"
    );
    assert!(!stdout.contains("Attach to which"), "{stdout}");
    // A session that isn't one.
    let out = run(&["attach", "ses_nope"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no background session ses_nope"));
    // Attaching says how to detach first (with no terminal, tmux itself
    // can't attach; the session keeps running and that's said too).
    let out = run(&["attach", "test1"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Ctrl-] detaches; the session keeps running."),
        "{stdout}"
    );
    assert!(
        stdout.contains("keeps running: telchar attach ses_test1 to go back"),
        "{stdout}"
    );
    assert!(t.running("ses_test1"));
    t.stop("ses_test1").unwrap();
    let _ = t.command().arg("kill-server").output();
}

#[tokio::test(flavor = "multi_thread")]
async fn attach_without_telchars_tmux_says_how_to_get_it() {
    let e = Env::new();
    let out = e.run(&["attach"]).await;
    // The test binary has no tmux beside it, and none is named.
    assert_ne!(out.code, Some(0), "{}", out.both());
    assert!(
        out.stderr
            .contains("background sessions need Telchar's own tmux"),
        "{}",
        out.both()
    );
}
