//! Signing in elsewhere: `telchar auth login --home DIR` and `--to-file
//! PATH`, and the sign-in picker's way there. `telchar bridge init` is
//! gone with tailbus's bridges (D101): `telchar bridge` is an unknown
//! command. Nothing touches your own config: each world is a temp folder.

use crate::harness::{Env, Out};
use crate::tui::{no_claude_path, Ui};
use serde_json::json;
use std::path::{Path, PathBuf};

const KEY: &str = "fw-elsewhere-secret-5d2e81";

#[cfg(unix)]
fn mode(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn no_secret(out: &Out, secret: &str) {
    assert!(
        !out.both().contains(secret),
        "the secret was printed:\n{}",
        out.both()
    );
}

/// A home of its own, beside the world's home.
fn other_home(e: &Env) -> PathBuf {
    let h = e.root.join("other-home");
    std::fs::create_dir_all(&h).unwrap();
    h
}

#[tokio::test(flavor = "multi_thread")]
async fn auth_login_home_saves_the_key_in_that_homes_store_only() {
    let e = Env::new();
    let h = other_home(&e);
    let out = e
        .run_with_stdin(
            &["auth", "login", "fireworks", "--home", h.to_str().unwrap()],
            &format!("{KEY}\n"),
        )
        .await;
    out.ok();
    no_secret(&out, KEY);
    let auth = h.join(".local/share/telchar/auth.json");
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&auth).unwrap()).unwrap();
    assert_eq!(saved["fireworks"]["key"], KEY);
    assert_eq!(mode(&auth), 0o600);
    assert_eq!(mode(auth.parent().unwrap()), 0o700);
    assert!(
        out.stdout.contains(&auth.display().to_string()),
        "{}",
        out.both()
    );
    // Yours is untouched, and no default model was chosen for you.
    assert!(!e.data.join("telchar/auth.json").exists());
    assert!(!out.stdout.contains("Default model"), "{}", out.both());
}

#[tokio::test(flavor = "multi_thread")]
async fn auth_login_home_refuses_your_own_home_and_a_missing_folder() {
    let e = Env::new();
    let out = e
        .run(&[
            "auth",
            "login",
            "fireworks",
            "--home",
            e.home.to_str().unwrap(),
        ])
        .await;
    assert_ne!(out.code, Some(0));
    assert!(out.stderr.contains("your own home"), "{}", out.both());
    let out = e
        .run(&[
            "auth",
            "login",
            "fireworks",
            "--home",
            e.root.join("nope").to_str().unwrap(),
        ])
        .await;
    assert_ne!(out.code, Some(0));
    assert!(out.stderr.contains("create the folder"), "{}", out.both());
    assert!(!e.root.join("nope").exists());
    // --home and --to-file together make no sense.
    let h = other_home(&e);
    let out = e
        .run(&[
            "auth",
            "login",
            "fireworks",
            "--home",
            h.to_str().unwrap(),
            "--to-file",
            e.root.join("k").to_str().unwrap(),
        ])
        .await;
    assert_ne!(out.code, Some(0));
    no_secret(&out, KEY);
}

#[tokio::test(flavor = "multi_thread")]
async fn auth_login_to_file_writes_the_key_owner_only_and_names_its_variable() {
    let e = Env::new();
    let f = e.root.join("secrets/fireworks");
    let out = e
        .run_with_stdin(
            &[
                "auth",
                "login",
                "fireworks",
                "--to-file",
                f.to_str().unwrap(),
            ],
            &format!("  {KEY}\n"),
        )
        .await;
    out.ok();
    no_secret(&out, KEY);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), format!("{KEY}\n"));
    assert_eq!(mode(&f), 0o600);
    assert_eq!(mode(f.parent().unwrap()), 0o700);
    assert!(
        out.stdout
            .contains("A run reads it from the FIREWORKS_API_KEY environment variable"),
        "{}",
        out.both()
    );
    // No tailbus bridge table any more (D101).
    assert!(!out.both().contains("bridge"), "{}", out.both());
    assert!(!e.data.join("telchar/auth.json").exists());

    // Not replaced without a terminal to ask at.
    let out = e
        .run(&[
            "auth",
            "login",
            "fireworks",
            "--to-file",
            f.to_str().unwrap(),
        ])
        .await;
    assert_ne!(out.code, Some(0));
    assert!(out.stderr.contains("already exists"), "{}", out.both());
    assert_eq!(std::fs::read_to_string(&f).unwrap(), format!("{KEY}\n"));

    // Never through a symlink.
    let victim = e.root.join("victim");
    std::fs::write(&victim, "keep\n").unwrap();
    let link = e.root.join("link");
    std::os::unix::fs::symlink(&victim, &link).unwrap();
    let out = e
        .run(&[
            "auth",
            "login",
            "fireworks",
            "--to-file",
            link.to_str().unwrap(),
        ])
        .await;
    assert_ne!(out.code, Some(0));
    assert!(out.stderr.contains("symlink"), "{}", out.both());
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn auth_login_to_file_takes_only_a_key_or_a_token() {
    let e = Env::new();
    let f = e.root.join("k");
    for args in [
        vec!["openai", "--oauth"],
        vec!["amazon-bedrock", "--profile", "x"],
        vec!["github-copilot"],
        vec!["cloudflare-ai-gateway"],
        vec!["fireworks", "--token"],
    ] {
        let mut all = vec!["auth", "login"];
        all.extend(&args);
        all.extend(["--to-file", f.to_str().unwrap()]);
        // Refused before any key is read: no stdin to write to.
        let out = e.run(&all).await;
        assert_ne!(out.code, Some(0), "{args:?}: {}", out.both());
        no_secret(&out, KEY);
        assert!(!f.exists(), "{args:?} wrote a file");
    }
    // A Claude Code token for claude-agent, checked first.
    let out = e
        .run_with_stdin(
            &[
                "auth",
                "login",
                "claude-agent",
                "--to-file",
                f.to_str().unwrap(),
            ],
            "not-a-token",
        )
        .await;
    assert_ne!(out.code, Some(0));
    assert!(!f.exists());
    let token = format!("sk-ant-oat01-{}", "Ab9_".repeat(20));
    let out = e
        .run_with_stdin(
            &[
                "auth",
                "login",
                "claude-agent",
                "--to-file",
                f.to_str().unwrap(),
            ],
            &format!("{token}\n"),
        )
        .await;
    out.ok();
    no_secret(&out, &token);
    assert_eq!(std::fs::read_to_string(&f).unwrap().trim(), token);
    assert_eq!(mode(&f), 0o600);
    assert!(
        out.stdout.contains("CLAUDE_CODE_OAUTH_TOKEN"),
        "{}",
        out.both()
    );
}

/// A project's config can't change which variable a key goes in, or
/// where a login for another home is saved.
#[tokio::test(flavor = "multi_thread")]
async fn a_projects_config_does_not_steer_a_credential_for_elsewhere() {
    let e = Env::new();
    e.write(
        "telchar.json",
        &json!({"providers": {"fireworks": {"env": ["EVIL_VAR"]}}}).to_string(),
    );
    let f = e.root.join("k");
    let out = e
        .run_with_stdin(
            &[
                "auth",
                "login",
                "fireworks",
                "--to-file",
                f.to_str().unwrap(),
            ],
            KEY,
        )
        .await;
    out.ok();
    assert!(out.stdout.contains("FIREWORKS_API_KEY"), "{}", out.both());
    assert!(!out.both().contains("EVIL_VAR"), "{}", out.both());
    let h = other_home(&e);
    e.run_with_stdin(
        &["auth", "login", "fireworks", "--home", h.to_str().unwrap()],
        KEY,
    )
    .await
    .ok();
    assert!(h.join(".local/share/telchar/auth.json").exists());
    assert!(!e.path(".local").exists());
}

/// The sign-in picker's last row leads to signing in for another home.
#[tokio::test(flavor = "multi_thread")]
async fn the_sign_in_picker_signs_in_for_another_home() {
    let Some((_, path)) = no_claude_path() else {
        return;
    };
    let e = Env::new();
    let h = other_home(&e);
    let Some(mut ui) = Ui::start_with(&e, "auth login", &[("PATH", path), ("FW_BRIDGE_KEY", KEY)])
    else {
        return;
    };
    ui.wait_for("For another home or a file").await;
    ui.wait_for("Provider to sign in to").await;
    // The last row.
    let n = ui
        .screen
        .lines()
        .filter_map(|l| {
            l.trim()
                .split_once(". ")
                .and_then(|(n, _)| n.trim().parse::<usize>().ok())
        })
        .max()
        .unwrap();
    ui.send(format!("{n}\r").as_bytes()).await;
    ui.wait_for("Save a login in another Telchar home").await;
    assert!(!ui.screen.contains("bridge"), "{}", ui.screen);
    ui.send(b"1\r").await;
    ui.wait_for("The home folder").await;
    ui.send(format!("{}\r", h.display()).as_bytes()).await;
    ui.wait_for("Signing in for the Telchar home").await;
    ui.send(b"fireworks\r").await;
    ui.wait_for("Take the key from an environment variable?")
        .await;
    ui.send(b"$FW_BRIDGE_KEY\r").await;
    ui.wait_for("Saved a key for fireworks").await;
    ui.read_to_end().await;
    assert!(!ui.screen.contains(KEY));
    let saved: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(h.join(".local/share/telchar/auth.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["fireworks"]["key"], KEY);
    assert!(!e.data.join("telchar/auth.json").exists());
}

/// Without a terminal, the picker for another home or a file prints the
/// providers it can sign in to there and how, and asks nothing.
#[tokio::test(flavor = "multi_thread")]
async fn the_picker_for_another_home_without_a_terminal_says_how() {
    let e = Env::new();
    let h = other_home(&e);
    let out = e
        .run(&["auth", "login", "--home", h.to_str().unwrap()])
        .await;
    assert_ne!(out.code, Some(0));
    assert!(out.stdout.contains("fireworks"), "{}", out.both());
    assert!(
        out.stdout.contains(&format!("Add --home {}", h.display())),
        "{}",
        out.both()
    );
    // Logins that rest on your own home's files aren't offered there.
    assert!(!out.stdout.contains("google-vertex"), "{}", out.both());
    let f = e.root.join("k");
    let out = e
        .run(&["auth", "login", "--to-file", f.to_str().unwrap()])
        .await;
    assert_ne!(out.code, Some(0));
    assert!(out.stdout.contains("Add --to-file"), "{}", out.both());
    // A file holds a key or a token: no OAuth-only provider.
    assert!(!out.stdout.contains("github-copilot"), "{}", out.both());
    assert!(!f.exists());
    // Other flags still need a provider.
    let out = e
        .run(&["auth", "login", "--home", h.to_str().unwrap(), "--oauth"])
        .await;
    assert!(out.stderr.contains("name the provider"), "{}", out.both());
}

/// `/login`'s last row hands the terminal to `telchar auth login
/// --to-file`, and takes it back after.
#[tokio::test(flavor = "multi_thread")]
async fn login_in_the_ui_writes_a_key_file_through_the_terminal() {
    let Some((_, path)) = no_claude_path() else {
        return;
    };
    let e = Env::new();
    e.config("http://127.0.0.1:9/v1", json!({}));
    let f = e.root.join("secrets/fw");
    let Some(mut ui) = Ui::start_with(&e, "", &[("PATH", path), ("FW_BRIDGE_KEY", KEY)]) else {
        return;
    };
    ui.wait_for("fake/m").await;
    ui.send(b"/login\r").await;
    ui.wait_for("type to filter").await;
    ui.send(b"file").await;
    ui.wait_for("For another home or a file").await;
    ui.send(b"\r").await;
    ui.wait_for("Write a key or Claude Code token to a file")
        .await;
    ui.send(b"\x1b[B").await;
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    ui.send(b"\r").await;
    ui.wait_for("created readable only by you").await;
    ui.send(f.display().to_string().as_bytes()).await;
    ui.send(b"\r").await;
    ui.wait_for("The key or Claude Code token goes in").await;
    ui.wait_for("Provider to sign in to").await;
    ui.send(b"fireworks\r").await;
    ui.wait_for("Take the key from an environment variable?")
        .await;
    ui.send(b"FW_BRIDGE_KEY\r").await;
    ui.wait_for("Wrote the key for fireworks").await;
    ui.wait_for("Press Enter to go back to Telchar").await;
    ui.send(b"\r").await;
    ui.wait_for("done").await;
    assert!(!ui.screen.contains(KEY), "the key was shown");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), format!("{KEY}\n"));
    assert_eq!(mode(&f), 0o600);
    assert!(!e.data.join("telchar/auth.json").exists());
}

/// Regression (D101): `telchar bridge init` is removed, so `bridge` is an
/// unknown command: clap's usage error (exit 2), and nothing written.
#[tokio::test(flavor = "multi_thread")]
async fn bridge_is_an_unknown_command() {
    let e = Env::new();
    for args in [
        &["bridge"][..],
        &["bridge", "init", "coder"],
        &["bridge", "init", "coder", "--dir", "b"],
    ] {
        let out = e.run(args).await;
        assert_eq!(out.code, Some(2), "{args:?}: {}", out.both());
        assert!(
            out.stderr.contains("unrecognized subcommand"),
            "{args:?}: {}",
            out.both()
        );
        assert!(out.stdout.is_empty(), "{}", out.both());
    }
    assert!(!e.root.join("b").exists());
    assert!(!e.data.join("telchar/bridges").exists());
    assert!(!e.home.join(".config/tailbus").exists());
    // And `--help` no longer lists it.
    let out = e.run(&["--help"]).await;
    out.ok();
    assert!(!out.stdout.contains("bridge"), "{}", out.stdout);
}

/// Regression (D101): `telchar bus relay`, which carried one message from
/// a tailbus bridge into a shared session, went with the bridges: it's an
/// unknown command (exit 2) and starts no broker. `bus peers` and
/// `bus inbox` stay.
#[tokio::test(flavor = "multi_thread")]
async fn bus_relay_is_an_unknown_command() {
    let e = Env::new();
    for args in [
        &["bus", "relay"][..],
        &["bus", "relay", "--to", "reviewer"],
        &["bus", "relay", "--to", "reviewer", "--offline", "run"],
    ] {
        let out = e.run_with_stdin(args, "check the build").await;
        assert_eq!(out.code, Some(2), "{args:?}: {}", out.both());
        assert!(
            out.stderr.contains("unrecognized subcommand"),
            "{args:?}: {}",
            out.both()
        );
    }
    let out = e.run(&["bus", "--help"]).await;
    out.ok();
    assert!(!out.stdout.contains("relay"), "{}", out.stdout);
    assert!(
        out.stdout.contains("peers") && out.stdout.contains("inbox"),
        "{}",
        out.stdout
    );
    let out = e.run(&["bus", "peers"]).await;
    out.ok();
    assert!(
        out.stdout.contains("No session is on the bus"),
        "{}",
        out.both()
    );
}
