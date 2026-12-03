//! oMLX from `/provider` in the UI: a server that wants a key, one that
//! isn't on its default port (the port dialog: a bad port, nothing there,
//! another kind of server, oMLX), the address saved in the global config
//! and used the next time, and Esc. The fake oMLX answers with the shapes
//! in `telchar-core/tests/fixtures/omlx`. Nothing here contacts port 8000:
//! each provider's address is a fake's (standing in for the default one)
//! or a closed port, and the other local providers are turned off.

use crate::harness::Env;
use crate::model::{Model, Script};
use crate::tui::Ui;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const KEY: &str = "test-omlx-key";

fn fixture(name: &str) -> String {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../telchar-core/tests/fixtures/omlx"
    );
    std::fs::read_to_string(std::path::Path::new(dir).join(name)).unwrap()
}

/// A fake server; `omlx` says whether it answers as oMLX (with a key) or
/// as vLLM.
async fn fake(omlx: bool) -> String {
    fake_with(omlx, Duration::ZERO).await
}

/// [`fake`], answering `/v1/models` only after `delay`.
async fn fake_with(omlx: bool, delay: Duration) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while !String::from_utf8_lossy(&buf).contains("\r\n\r\n") {
                    match s.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let keyed = head
                    .lines()
                    .any(|l| l.eq_ignore_ascii_case(&format!("authorization: Bearer {KEY}")));
                if path == "/v1/models" {
                    tokio::time::sleep(delay).await;
                }
                let (status, body) = match (omlx, path.as_str(), keyed) {
                    (true, "/health", _) => (200, fixture("health.json")),
                    (true, "/v1/models", true) => (200, fixture("models.json")),
                    // A key, but not the one oMLX was started with.
                    (true, _, false)
                        if head.to_ascii_lowercase().contains("\r\nauthorization:") =>
                    {
                        (401, fixture("invalid-key.json"))
                    }
                    (true, _, _) => (401, fixture("unauthorized.json")),
                    (false, "/health", _) => (200, String::new()),
                    (false, _, _) => (
                        200,
                        json!({"data": [{"id": "test-model", "owned_by": "vllm"}]}).to_string(),
                    ),
                };
                let _ = s
                    .write_all(
                        format!(
                            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            });
        }
    });
    format!("http://{addr}/v1")
}

/// `telchar auth login omlx` with `key` typed: how a key is saved from a
/// terminal, the only way besides the key entry in the UI.
async fn auth_login(e: &Env, key: &str, vars: &[(&str, &str)]) -> crate::harness::Out {
    use tokio::io::AsyncWriteExt as _;
    let mut c = e.command(&["auth", "login", "omlx"]);
    c.envs(vars.iter().copied())
        .stdin(std::process::Stdio::piped());
    let mut child = c.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(format!("{key}\n").as_bytes())
        .await
        .unwrap();
    drop(stdin);
    crate::harness::finish(child).await
}

/// A port on 127.0.0.1 that nothing answers on, for as long as it lives.
/// A socket is bound to it but never listens, so connecting is refused,
/// and the port stays taken: a port only freed again could be handed to
/// another test's server meanwhile, which then answers on it. Shown as
/// the port number.
struct ClosedPort {
    _socket: std::os::fd::OwnedFd,
    port: u16,
}

impl std::fmt::Display for ClosedPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.port)
    }
}

fn closed_port() -> ClosedPort {
    use std::os::fd::{FromRawFd, OwnedFd};
    // SAFETY: plain socket calls on a socket this function owns, with an
    // address struct of the size passed.
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
        assert!(fd >= 0, "socket: {}", std::io::Error::last_os_error());
        let socket = OwnedFd::from_raw_fd(fd);
        let mut addr: libc::sockaddr_in = std::mem::zeroed();
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        {
            addr.sin_len = std::mem::size_of::<libc::sockaddr_in>() as u8;
        }
        addr.sin_family = libc::AF_INET as libc::sa_family_t;
        addr.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
        let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        let at = &mut addr as *mut libc::sockaddr_in as *mut libc::sockaddr;
        assert_eq!(
            libc::bind(fd, at, len),
            0,
            "bind: {}",
            std::io::Error::last_os_error()
        );
        assert_eq!(
            libc::getsockname(fd, at, &mut len),
            0,
            "getsockname: {}",
            std::io::Error::last_os_error()
        );
        ClosedPort {
            _socket: socket,
            port: u16::from_be(addr.sin_port),
        }
    }
}

fn port(base: &str) -> String {
    base.rsplit(':')
        .next()
        .unwrap()
        .trim_end_matches("/v1")
        .to_string()
}

/// The world: the scripted model as `fake/m`, oMLX at `omlx_base`, the
/// other local providers off.
fn world(model: &str, omlx_base: &str) -> Env {
    let e = Env::new();
    let off = json!({"local": false});
    e.config(
        model,
        json!({"providers": {
            "fake": {
                "protocol": "openai-chat",
                "settings": {"baseURL": model, "apiKey": "test-key"},
                "models": {"m": {"limit": {"context": 100000}}}
            },
            "omlx": {"settings": {"baseURL": omlx_base}},
            "lmstudio": off, "ollama": off, "vllm": off, "llamacpp": off,
        }}),
    );
    e
}

fn saved_base(e: &Env) -> Option<String> {
    let t = std::fs::read_to_string(e.config_dir.join("telchar.json")).ok()?;
    let v: Value = serde_json::from_str(&t).ok()?;
    v["providers"]["omlx"]["settings"]["baseURL"]
        .as_str()
        .map(str::to_string)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_wants_a_key_asks_for_it_then_its_models_load() {
    let m = Model::start(Script::new()).await;
    let base = fake(true).await;
    let e = world(&m.url, &base);
    let Some(mut ui) = Ui::start(&e, "") else {
        return;
    };
    ui.wait_for("fake/m").await;
    // Detected without a key: it wants one.
    ui.send(b"/provider\r").await;
    ui.wait_for("local · needs a key").await;
    ui.send(b"\x1b").await;
    ui.wait_gone("needs a key").await;
    // Choosing it goes straight to the key entry.
    ui.send(b"/provider omlx\r").await;
    ui.wait_for("API key for oMLX").await;
    ui.send(format!("{KEY}\r").as_bytes()).await;
    ui.wait_for("Saved").await;
    ui.send(b"\r").await;
    // Esc alone, read before anything else is sent (an Esc read together
    // with the next key is taken for Alt+that key).
    ui.send(b"\x1b").await;
    ui.wait_gone("Sign in").await;
    // Saved the usual way, then asked with it: its models load and one is
    // chosen.
    ui.wait_for("omlx/test-model").await;
    let auth = std::fs::read_to_string(e.data.join("telchar/auth.json")).unwrap();
    assert!(auth.contains(KEY) && auth.contains("omlx"));
    let cfg = std::fs::read_to_string(e.config_dir.join("telchar.json")).unwrap();
    assert!(!cfg.contains(KEY), "the key is never in the config");
    assert_eq!(saved_base(&e).as_deref(), Some(base.as_str()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    ui.send(b"/model\r").await;
    ui.wait_for("262K context").await;
    ui.send(b"\x1b").await;
    ui.wait_gone("262K context").await;
    ui.quit_reading().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn not_found_on_its_port_it_asks_which_port_and_saves_the_answer() {
    let m = Model::start(Script::new()).await;
    let omlx = fake(true).await;
    let vllm = fake(false).await;
    let first = closed_port();
    let e = world(&m.url, &format!("http://127.0.0.1:{first}/v1"));
    auth_login(&e, KEY, &[]).await.ok();
    let key: [(&str, &str); 0] = [];
    let Some(mut ui) = Ui::start_with(&e, "", &key) else {
        return;
    };
    ui.wait_for("fake/m").await;
    ui.send(b"/provider omlx\r").await;
    ui.wait_for(&format!("isn't answering on port {first}"))
        .await;
    ui.wait_for("Which port is it on?").await;
    // A bad port: refused before anything is asked.
    ui.send(b"70000\r").await;
    ui.wait_for("isn't a port number").await;
    // Nothing there.
    let nothing = closed_port();
    ui.send(format!("\x15{nothing}\r").as_bytes()).await;
    ui.wait_for(&format!("Nothing is answering on {nothing}"))
        .await;
    // Another kind of server.
    let other = port(&vllm);
    ui.send(format!("\x15{other}\r").as_bytes()).await;
    ui.wait_for(&format!("{other} answers, but not as oMLX"))
        .await;
    assert_eq!(
        saved_base(&e).as_deref(),
        Some(format!("http://127.0.0.1:{first}/v1").as_str())
    );
    // oMLX: saved in the global config, said so, and its models load.
    let right = port(&omlx);
    ui.send(format!("\x15{right}\r").as_bytes()).await;
    ui.wait_for("is saved in").await;
    ui.wait_for("model: omlx/test-model").await;
    assert_eq!(saved_base(&e).as_deref(), Some(omlx.as_str()));
    ui.quit_reading().await;
    // The next time, the saved address is used: listed with the key.
    let Some(mut ui) = Ui::start_with(&e, "", &key) else {
        return;
    };
    ui.wait_for("fake/m").await;
    ui.send(b"/provider\r").await;
    ui.wait_for("2 models").await;
    ui.send(b"\x1b").await;
    ui.wait_gone("2 models").await;
    ui.quit_reading().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn esc_cancels_the_port_question_and_changes_nothing() {
    let m = Model::start(Script::new()).await;
    let first = closed_port();
    let e = world(&m.url, &format!("http://127.0.0.1:{first}/v1"));
    let before = std::fs::read_to_string(e.config_dir.join("telchar.json")).unwrap();
    let Some(mut ui) = Ui::start(&e, "") else {
        return;
    };
    ui.wait_for("fake/m").await;
    ui.send(b"/provider omlx\r").await;
    ui.wait_for("Which port is it on?").await;
    ui.send(b"8001").await;
    ui.send(b"\x1b").await;
    ui.wait_gone("Which port is it on?").await;
    assert_eq!(
        std::fs::read_to_string(e.config_dir.join("telchar.json")).unwrap(),
        before
    );
    ui.quit_reading().await;
}

/// Regression (review): a typed port that answered but wanted a key was
/// saved at once, and a saved address gets the key unprompted. It's saved
/// only once the key works there.
#[tokio::test(flavor = "multi_thread")]
async fn a_typed_address_is_saved_only_after_a_key_works_there() {
    let m = Model::start(Script::new()).await;
    let omlx = fake(true).await;
    let first = closed_port();
    let first_base = format!("http://127.0.0.1:{first}/v1");
    let e = world(&m.url, &first_base);
    let Some(mut ui) = Ui::start(&e, "") else {
        return;
    };
    ui.wait_for("fake/m").await;
    ui.send(b"/provider omlx\r").await;
    ui.wait_for("Which port is it on?").await;
    ui.send(format!("{}\r", port(&omlx)).as_bytes()).await;
    ui.wait_for("API key for oMLX").await;
    assert_eq!(
        saved_base(&e).as_deref(),
        Some(first_base.as_str()),
        "not saved before a key worked"
    );
    ui.send(format!("{KEY}\r").as_bytes()).await;
    ui.wait_for("Saved").await;
    ui.send(b"\r").await;
    // Esc alone, read before anything else is sent (an Esc read together
    // with the next key is taken for Alt+that key).
    ui.send(b"\x1b").await;
    ui.wait_gone("Sign in").await;
    ui.wait_for("omlx/test-model").await;
    ui.wait_for("is saved in").await;
    assert_eq!(saved_base(&e).as_deref(), Some(omlx.as_str()));
    ui.quit_reading().await;
}

/// Regression (review): when the address can't be saved, the typed one is
/// still the one used after the key is given, not the default.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_typed_address_is_used_even_when_it_cant_be_saved() {
    use std::os::unix::fs::PermissionsExt;
    let m = Model::start(Script::new()).await;
    let omlx = fake(true).await;
    let first = closed_port();
    let e = world(&m.url, &format!("http://127.0.0.1:{first}/v1"));
    let before = std::fs::read_to_string(e.config_dir.join("telchar.json")).unwrap();
    let Some(mut ui) = Ui::start(&e, "") else {
        return;
    };
    ui.wait_for("fake/m").await;
    // The config folder can't be written from now on.
    let dir = e.config_dir.clone();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    struct Restore(std::path::PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
        }
    }
    let _restore = Restore(dir);
    ui.send(b"/provider omlx\r").await;
    ui.wait_for("Which port is it on?").await;
    ui.send(format!("{}\r", port(&omlx)).as_bytes()).await;
    ui.wait_for("API key for oMLX").await;
    ui.send(format!("{KEY}\r").as_bytes()).await;
    ui.wait_for("Saved").await;
    ui.send(b"\r").await;
    // Esc alone, read before anything else is sent (an Esc read together
    // with the next key is taken for Alt+that key).
    ui.send(b"\x1b").await;
    ui.wait_gone("Sign in").await;
    ui.wait_for("could not save its address").await;
    ui.wait_for("omlx/test-model").await;
    assert_eq!(
        std::fs::read_to_string(e.config_dir.join("telchar.json")).unwrap(),
        before
    );
    ui.quit_reading().await;
}

/// A key pasted into the key entry (bracketed paste, as a terminal sends
/// Cmd+V) goes into the hidden field: never the prompt, the screen or the
/// prompt history.
#[tokio::test(flavor = "multi_thread")]
async fn a_pasted_key_fills_the_hidden_field_only() {
    let m = Model::start(Script::new()).await;
    let base = fake(true).await;
    let e = world(&m.url, &base);
    let Some(mut ui) = Ui::start(&e, "") else {
        return;
    };
    ui.wait_for("fake/m").await;
    ui.send(b"/provider omlx\r").await;
    ui.wait_for("API key for oMLX").await;
    ui.send(format!("\x1b[200~{KEY}\x1b[201~").as_bytes()).await;
    ui.wait_for(&"•".repeat(KEY.len())).await;
    ui.send(b"\r").await;
    ui.wait_for("Saved").await;
    ui.send(b"\r").await;
    // Esc alone, read before anything else is sent (an Esc read together
    // with the next key is taken for Alt+that key).
    ui.send(b"\x1b").await;
    ui.wait_gone("Sign in").await;
    ui.wait_for("omlx/test-model").await;
    ui.quit_reading().await;
    assert!(!ui.screen.contains(KEY), "the key was drawn");
    let history = e.data.join("telchar/prompt-history.jsonl");
    let h = std::fs::read_to_string(&history).unwrap_or_default();
    assert!(!h.contains(KEY), "{h}");
}

/// The maintainer's decision: no variable for oMLX's key. A garbage
/// `OMLX_API_KEY` is ignored; the key saved with `telchar auth login omlx`
/// is used, and stays saved for the next start.
#[tokio::test(flavor = "multi_thread")]
async fn the_saved_key_is_used_and_the_variable_never_is() {
    let m = Model::start(Script::new()).await;
    let base = fake(true).await;
    let e = world(&m.url, &base);
    let garbage = [("OMLX_API_KEY", "garbage-from-the-environment")];
    auth_login(&e, KEY, &garbage).await.ok();
    for _ in 0..2 {
        // Each start uses the saved key, never asking again.
        let Some(mut ui) = Ui::start_with(&e, "", &garbage) else {
            return;
        };
        ui.wait_for("fake/m").await;
        ui.send(b"/provider omlx\r").await;
        ui.wait_for("model: omlx/test-model").await;
        assert!(!ui.screen.contains("API key for oMLX"), "asked again");
        assert!(!ui.screen.contains("garbage"));
        ui.quit_reading().await;
    }
}

/// A key saved from another terminal while the UI runs is the one its
/// next probe sends (the maintainer's UI kept an older one).
#[tokio::test(flavor = "multi_thread")]
async fn a_key_saved_elsewhere_is_used_by_a_running_ui() {
    let m = Model::start(Script::new()).await;
    let base = fake(true).await;
    let e = world(&m.url, &base);
    auth_login(&e, "sk-old-wrong-key-0000", &[]).await.ok();
    let Some(mut ui) = Ui::start(&e, "") else {
        return;
    };
    ui.wait_for("fake/m").await;
    ui.send(b"/provider omlx\r").await;
    // The refusal says where, why, and which key.
    ui.wait_for("rejected the saved key (…0000): Invalid API key")
        .await;
    // Out of the key entry, its methods and the list.
    for _ in 0..3 {
        ui.send(b"\x1b").await;
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    ui.wait_gone("Sign in").await;
    auth_login(&e, KEY, &[]).await.ok();
    tokio::time::sleep(Duration::from_millis(300)).await;
    ui.send(b"/provider omlx\r").await;
    ui.wait_for("model: omlx/test-model").await;
    ui.quit_reading().await;
}

/// `telchar models omlx` with a refused key says the same, once.
#[tokio::test(flavor = "multi_thread")]
async fn models_with_a_refused_key_says_where_why_and_which_key() {
    let m = Model::start(Script::new()).await;
    let base = fake(true).await;
    let e = world(&m.url, &base);
    auth_login(&e, "sk-old-wrong-key-0000", &[]).await.ok();
    let mut c = e.command(&["models", "omlx"]);
    c.env("OMLX_API_KEY", KEY);
    let out = crate::harness::finish(c.spawn().unwrap()).await;
    let err = out.stderr.clone();
    let at = base.trim_start_matches("http://").trim_end_matches("/v1");
    assert!(
        err.contains(&format!("oMLX (local) at {at} rejected the saved key (…0000): Invalid API key. Use the API key from this machine's oMLX settings")),
        "{err}"
    );
    assert!(!err.contains("HTTP 401: HTTP 401"), "{err}");
    assert!(!err.contains("sk-old-wrong") && !err.contains(KEY), "{err}");
}

/// A terminal without bracketed paste types the key as keystrokes: they go
/// to the hidden field too, never the prompt.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_typed_as_keystrokes_fills_the_hidden_field_only() {
    let m = Model::start(Script::new()).await;
    let base = fake(true).await;
    let e = world(&m.url, &base);
    let Some(mut ui) = Ui::start(&e, "") else {
        return;
    };
    ui.wait_for("fake/m").await;
    ui.send(b"/provider omlx\r").await;
    ui.wait_for("API key for oMLX").await;
    ui.send(KEY.as_bytes()).await;
    ui.wait_for(&"•".repeat(KEY.len())).await;
    ui.send(b"\r").await;
    ui.wait_for("Saved").await;
    ui.send(b"\r").await;
    // Esc alone, read before anything else is sent (an Esc read together
    // with the next key is taken for Alt+that key).
    ui.send(b"\x1b").await;
    ui.wait_gone("Sign in").await;
    ui.wait_for("omlx/test-model").await;
    ui.quit_reading().await;
    assert!(!ui.screen.contains(KEY), "the key was drawn");
    let h =
        std::fs::read_to_string(e.data.join("telchar/prompt-history.jsonl")).unwrap_or_default();
    assert!(!h.contains(KEY), "{h}");
}

/// Regression (maintainer's report): a key pasted right after choosing
/// oMLX, while the server is still being asked and before the key entry
/// opens, landed in the prompt. It waits for the key entry instead.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_pasted_before_the_key_entry_opens_waits_for_it() {
    let m = Model::start(Script::new()).await;
    let base = fake_with(true, Duration::from_millis(1500)).await;
    let e = world(&m.url, &base);
    let Some(mut ui) = Ui::start(&e, "") else {
        return;
    };
    ui.wait_for("fake/m").await;
    ui.send(b"/provider omlx\r").await;
    ui.wait_for("Asking oMLX").await;
    ui.send(format!("\x1b[200~{KEY}\x1b[201~").as_bytes()).await;
    ui.wait_for("API key for oMLX").await;
    ui.wait_for(&"•".repeat(KEY.len())).await;
    assert!(!ui.screen.contains(KEY), "the key was drawn");
    ui.send(b"\r").await;
    ui.wait_for("Saved").await;
    ui.send(b"\r").await;
    // Esc alone, read before anything else is sent (an Esc read together
    // with the next key is taken for Alt+that key).
    ui.send(b"\x1b").await;
    ui.wait_gone("Sign in").await;
    ui.wait_for("omlx/test-model").await;
    ui.quit_reading().await;
    assert!(!ui.screen.contains(KEY), "the key was drawn");
}
