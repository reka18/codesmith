//! oMLX as a built-in local provider, against a fake server that answers
//! with oMLX's shapes (`tests/fixtures/omlx`).
//!
//! Where the shapes come from:
//! - captured from a real oMLX 0.8.0 without a key: `health.json` (the
//!   model name replaced with `test-model`, the memory figure rounded) and
//!   `unauthorized.json`;
//! - built from oMLX's source (`omlx/server.py`, `ModelInfo`, its error
//!   bodies and its streaming code), not captured: `models.json`,
//!   `invalid-key.json`, `busy.json`, `chat-text.sse` and `chat-tool.sse`.
//!
//! No test here contacts a real address: every provider points at a fake
//! server on a port of its own, never 8000.

mod support;

use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};
use support::Quiet;
use telchar_core::config::{Config, Loaded};
use telchar_core::permission::{Fixed, Reply};
use telchar_core::providers::live;
use telchar_core::providers::local::{self, Kind, Probe};
use telchar_core::session::{Options, Session};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/omlx");

fn fixture(name: &str) -> String {
    std::fs::read_to_string(Path::new(FIXTURES).join(name)).unwrap()
}

/// The key the fake server was started with.
const KEY: &str = "test-omlx-key";

/// A request the fake got.
#[derive(Debug, Clone)]
struct Req {
    path: String,
    authorization: Option<String>,
    body: Value,
}

/// An answer: status, extra headers, content type and body.
type Answer = (u16, Vec<(&'static str, String)>, &'static str, String);
type Handler = Arc<dyn Fn(&Req, usize) -> Answer + Send + Sync>;

struct Fake {
    origin: String,
    seen: Arc<Mutex<Vec<Req>>>,
}

impl Fake {
    fn base(&self) -> String {
        format!("{}/v1", self.origin)
    }
    fn seen(&self) -> Vec<Req> {
        self.seen.lock().unwrap().clone()
    }
}

/// A fake server; the handler gets each request and how many came before.
async fn serve(handler: Handler) -> Fake {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", l.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let (log, handler) = (log.clone(), handler.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = vec![0u8; 65536];
                let (head, body) = loop {
                    let n = s.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(i) = text.find("\r\n\r\n") {
                        let len = text[..i]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if buf.len() >= i + 4 + len {
                            break (text[..i].to_string(), text[i + 4..].to_string());
                        }
                    }
                };
                let req = Req {
                    path: head.split_whitespace().nth(1).unwrap_or("").into(),
                    authorization: head.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("authorization")
                            .then(|| v.trim().to_string())
                    }),
                    body: serde_json::from_str(&body).unwrap_or(Value::Null),
                };
                let n = {
                    let mut l = log.lock().unwrap();
                    l.push(req.clone());
                    l.len() - 1
                };
                let (status, headers, ctype, body) = handler(&req, n);
                let extra: String = headers
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}\r\n"))
                    .collect();
                let resp = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: {ctype}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            });
        }
    });
    Fake { origin, seen }
}

fn json_answer(status: u16, body: String) -> Answer {
    (status, vec![], "application/json", body)
}

/// oMLX as started with `--api-key`: `/health` open, the rest wants the key.
fn omlx_handler() -> Handler {
    Arc::new(|r, _| {
        let authorized = r.authorization.as_deref() == Some(&format!("Bearer {KEY}"));
        match (r.path.as_str(), authorized, r.authorization.is_some()) {
            ("/health", _, _) => json_answer(200, fixture("health.json")),
            (_, false, false) => json_answer(401, fixture("unauthorized.json")),
            (_, false, true) => json_answer(401, fixture("invalid-key.json")),
            ("/v1/models", true, _) => json_answer(200, fixture("models.json")),
            ("/v1/chat/completions", true, _) => {
                let after_tool = r.body["messages"]
                    .as_array()
                    .is_some_and(|m| m.iter().any(|m| m["role"] == "tool"));
                let wants_tool = r.body["messages"].to_string().contains("use a tool");
                let sse = if wants_tool && !after_tool {
                    fixture("chat-tool.sse")
                } else {
                    fixture("chat-text.sse")
                };
                (200, vec![], "text/event-stream", sse)
            }
            _ => json_answer(404, r#"{"detail":"Not Found"}"#.into()),
        }
    })
}

/// vLLM: an empty `/health`, its own models.
fn vllm_handler() -> Handler {
    Arc::new(|r, _| {
        match r.path.as_str() {
        "/health" => json_answer(200, String::new()),
        "/v1/models" => json_answer(
            200,
            json!({"object": "list", "data": [{"id": "test-model", "object": "model", "owned_by": "vllm", "max_model_len": 4096}]}).to_string(),
        ),
        _ => json_answer(404, "{}".into()),
    }
    })
}

static GLOBAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The environment's data folder in a temporary one, one test at a time.
async fn isolated() -> tokio::sync::MutexGuard<'static, ()> {
    let g = GLOBAL.lock().await;
    support::isolate();
    std::env::remove_var("OMLX_API_KEY");
    g
}

fn config(v: Value) -> Config {
    let mut c: Config = serde_json::from_value(v).unwrap();
    c.models_dev = Some(Arc::new(telchar_core::catalog::ModelsDev::fixed(
        (*telchar_core::catalog::bundled()).clone(),
    )));
    c
}

fn omlx_at(base: &str, extra: Value) -> Config {
    let mut v = json!({"providers": {"omlx": {"settings": {"baseURL": base}}}});
    telchar_core::config::merge(&mut v, extra);
    config(v)
}

// ---------------------------------------------------------------------------
// The built-in provider.

#[test]
fn omlx_is_built_in_and_local() {
    let c = config(json!({}));
    let p = c.provider("omlx").expect("built in");
    assert_eq!(p.name.as_deref(), Some("oMLX (local)"));
    assert_eq!(p.protocol, Some(telchar_ai::Protocol::OpenaiChat));
    assert_eq!(
        p.settings.base_url.as_deref(),
        Some("http://127.0.0.1:8000/v1")
    );
    assert!(p.env.is_empty(), "no key variable: {:?}", p.env);
    assert!(local::providers(&c).contains(&"omlx".to_string()));
    assert_eq!(local::kind("omlx", &p.settings), Some(Kind::Omlx));
    assert!(telchar_core::providers::verified::verified("omlx"));
    // Its default port is vLLM's too; both stay built in.
    assert_eq!(
        c.provider("vllm").unwrap().settings.base_url,
        p.settings.base_url
    );
    // The key is never sent to the default port unprompted.
    let c = config(json!({"providers": {"omlx": {"settings": {"apiKey": "sk-x"}}}}));
    assert_eq!(
        local::unprompted_key(&c, "omlx", &c.provider("omlx").unwrap()),
        None
    );
}

#[test]
fn a_user_entry_with_only_a_base_url_keeps_the_rest_of_the_built_in() {
    let c = omlx_at("http://127.0.0.1:8001/v1", json!({}));
    let p = c.provider("omlx").unwrap();
    assert_eq!(p.name.as_deref(), Some("oMLX (local)"));
    assert!(p.env.is_empty(), "no key variable: {:?}", p.env);
    assert_eq!(
        p.settings.base_url.as_deref(),
        Some("http://127.0.0.1:8001/v1")
    );
    assert_eq!(local::kind("omlx", &p.settings), Some(Kind::Omlx));
    // A configured address is vouched for: its key goes there.
    let c = omlx_at(
        "http://127.0.0.1:8001/v1",
        json!({"providers": {"omlx": {"settings": {"apiKey": "sk-x"}}}}),
    );
    assert_eq!(
        local::unprompted_key(&c, "omlx", &c.provider("omlx").unwrap()).as_deref(),
        Some("sk-x")
    );
    // An older hand-written entry with `discovery: "openai"` keeps working.
    let c = omlx_at(
        "http://127.0.0.1:8001/v1",
        json!({"providers": {"omlx": {"settings": {"discovery": "openai"}}}}),
    );
    let p = c.provider("omlx").unwrap();
    assert_eq!(local::kind("omlx", &p.settings), Some(Kind::OpenAi));
}

#[test]
fn an_omlx_model_is_treated_as_a_local_server() {
    // Titles wait, background summaries wait, the prefix stays the same:
    // all follow from `local`, which a loopback oMLX gets without config.
    let c = config(json!({"providers": {"omlx": {"models": {"test-model": {}}}}}));
    let m = c.resolve_model("omlx/test-model").unwrap();
    assert!(m.local, "{m:?}");
    let c = omlx_at(
        "http://192.168.1.20:8000/v1",
        json!({"providers": {"omlx": {"models": {"test-model": {}}}}}),
    );
    assert!(c.resolve_model("omlx/test-model").unwrap().local);
}

// ---------------------------------------------------------------------------
// Discovery.

#[tokio::test]
async fn discovery_with_the_key_lists_omlxs_chat_models_with_their_context() {
    let _g = isolated().await;
    let s = serve(omlx_handler()).await;
    let c = omlx_at(&s.base(), json!({}));
    let p = local::connect(&c, &live::file(), "omlx", &s.base(), Some(KEY)).await;
    assert_eq!(p, Probe::Listed(2));
    assert_eq!(local::probe("omlx"), Some(Probe::Listed(2)));
    assert_eq!(
        c.list_models("omlx", &["chat"]),
        ["test-model", "test-vision-model"]
    );
    let kept = live::derive("omlx", &live::load_in(&live::file(), "omlx").unwrap(), &[]);
    let m = kept.iter().find(|m| m.id == "test-model").unwrap();
    assert_eq!(m.limit.context, 262_144);
    let v = kept.iter().find(|m| m.id == "test-vision-model").unwrap();
    assert_eq!(v.limit.context, 32_768);
    assert!(v.capabilities.input.iter().any(|i| i == "image"));
    assert!(!kept
        .iter()
        .any(|m| m.id == "test-embedding" || m.id == "markitdown"));
    // `/health` first, without a key needed; the list with the key.
    let seen = s.seen();
    assert_eq!(seen[0].path, "/health");
    assert_eq!(seen[1].path, "/v1/models");
    assert_eq!(
        seen[1].authorization.as_deref(),
        Some("Bearer test-omlx-key")
    );
    // The model resolves with that context, no config needed.
    let r = c.resolve_model("omlx/test-model").unwrap();
    assert_eq!(r.context, Some(262_144));
}

#[tokio::test]
async fn a_server_that_wants_a_key_needs_one() {
    let _g = isolated().await;
    let s = serve(omlx_handler()).await;
    let c = omlx_at(&s.base(), json!({}));
    for key in [None, Some("wrong-key"), Some("")] {
        let p = local::connect(&c, &live::file(), "omlx", &s.base(), key).await;
        assert_eq!(p, Probe::NeedsKey, "{key:?}");
    }
    // The unprompted listing says the same, and the sign-in list then
    // offers a key for it.
    let found = local::discover_providers(&c, &live::file(), &["omlx".into()]).await;
    assert!(found.is_empty());
    assert_eq!(local::probe("omlx"), Some(Probe::NeedsKey));
    // Nothing is kept from a refused list.
    assert!(c.list_models("omlx", &["chat"]).is_empty());
}

#[tokio::test]
async fn any_local_server_answering_401_or_403_needs_a_key() {
    let _g = isolated().await;
    for status in [401u16, 403] {
        let s = serve(Arc::new(move |_, _| {
            json_answer(status, r#"{"error": "Unauthorized"}"#.into())
        }))
        .await;
        for (id, discovery) in [
            ("lmstudio", None),
            ("ollama", None),
            ("box", Some("openai")),
        ] {
            let mut settings = json!({"baseURL": s.base()});
            if let Some(d) = discovery {
                settings["discovery"] = json!(d);
            }
            let c = config(json!({"providers": {id: {"settings": settings}}}));
            let found = local::discover_providers(&c, &live::file(), &[id.into()]).await;
            assert!(found.is_empty());
            assert_eq!(local::probe(id), Some(Probe::NeedsKey), "{id} {status}");
            let choices = telchar_core::providers::signin::choices(
                &c,
                &telchar_core::paths::auth_file(),
                &telchar_core::providers::process_env(),
            );
            assert!(
                choices.iter().any(|ch| ch.id == id),
                "{id}: a key can be given"
            );
        }
    }
}

#[tokio::test]
async fn omlx_and_vllm_on_one_port_tell_each_other_apart() {
    let _g = isolated().await;
    // oMLX where vLLM is looked for: not vLLM.
    let o = serve(omlx_handler()).await;
    let c = config(json!({"providers": {"vllm": {"settings": {"baseURL": o.base()}}}}));
    local::discover_providers(&c, &live::file(), &["vllm".into()]).await;
    assert_eq!(local::probe("vllm"), Some(Probe::NotThisServer));
    assert!(
        !o.seen().iter().any(|r| r.path == "/v1/models"),
        "the list isn't asked for"
    );
    // vLLM where oMLX is looked for: not oMLX, and no key is sent to it.
    let v = serve(vllm_handler()).await;
    let c = omlx_at(&v.base(), json!({}));
    let p = local::connect(&c, &live::file(), "omlx", &v.base(), Some(KEY)).await;
    assert_eq!(p, Probe::NotThisServer);
    assert!(
        v.seen().iter().all(|r| r.path == "/health"),
        "{:?}",
        v.seen()
    );
    // Regression (review): the key went to `/health` before anything said
    // it was oMLX. Neither server ever sees it.
    let p = local::connect(
        &omlx_at(&o.base(), json!({})),
        &live::file(),
        "omlx",
        &o.base(),
        Some(KEY),
    )
    .await;
    assert_eq!(p, Probe::Listed(2));
    for r in v.seen() {
        assert_eq!(r.authorization, None, "{r:?}");
    }
    for r in o.seen().iter().filter(|r| r.path == "/health") {
        assert_eq!(r.authorization, None, "{r:?}");
    }
    // A server whose models are none of oMLX's is another server too.
    let other = serve(Arc::new(|r, _| match r.path.as_str() {
        "/health" => json_answer(200, fixture("health.json")),
        _ => json_answer(
            200,
            json!({"data": [{"id": "x", "owned_by": "someone"}]}).to_string(),
        ),
    }))
    .await;
    let c = omlx_at(&other.base(), json!({}));
    let p = local::connect(&c, &live::file(), "omlx", &other.base(), None).await;
    assert_eq!(p, Probe::NotThisServer);
}

/// Regression (review): a server that answers 401 to everything counted
/// as oMLX and got the key on `/v1/models`. It's another server, and it
/// never sees the key.
#[tokio::test]
async fn a_server_refusing_everything_is_not_omlx_and_never_gets_the_key() {
    let _g = isolated().await;
    for status in [401u16, 403] {
        let s = serve(Arc::new(move |_, _| {
            json_answer(status, fixture("unauthorized.json"))
        }))
        .await;
        let c = omlx_at(&s.base(), json!({}));
        let p = local::connect(&c, &live::file(), "omlx", &s.base(), Some(KEY)).await;
        assert_eq!(p, Probe::NotThisServer, "{status}");
        assert!(!s.seen().is_empty());
        for r in s.seen() {
            assert_eq!(r.authorization, None, "{status}: {r:?}");
            assert_eq!(r.path, "/health");
        }
    }
}

#[tokio::test]
async fn nothing_answering_and_a_busy_server_are_told_apart() {
    let _g = isolated().await;
    // A port with nothing on it.
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let a = l.local_addr().unwrap();
        drop(l);
        format!("http://{a}/v1")
    };
    let c = omlx_at(&closed, json!({}));
    let p = local::connect(&c, &live::file(), "omlx", &closed, Some(KEY)).await;
    assert_eq!(p, Probe::NotAnswering);
    // Busy: a 503 with oMLX's queue-full body.
    let s = serve(Arc::new(|r, _| match r.path.as_str() {
        "/health" => json_answer(200, fixture("health.json")),
        _ => (
            503,
            vec![("retry-after", "1".into())],
            "application/json",
            fixture("busy.json"),
        ),
    }))
    .await;
    let c = omlx_at(&s.base(), json!({}));
    match local::connect(&c, &live::file(), "omlx", &s.base(), Some(KEY)).await {
        Probe::Failed(e) => assert!(e.contains("503"), "{e}"),
        p => panic!("{p:?}"),
    }
    // Loading its models: `/health` 503 with oMLX's body still says oMLX.
    let s = serve(Arc::new(|r, _| match r.path.as_str() {
        "/health" => json_answer(503, fixture("health.json").replace("healthy", "loading")),
        _ => json_answer(200, fixture("models.json")),
    }))
    .await;
    let c = omlx_at(&s.base(), json!({}));
    assert_eq!(
        local::connect(&c, &live::file(), "omlx", &s.base(), None).await,
        Probe::Listed(2)
    );
}

#[test]
fn the_omlx_list_reader_is_strict_about_whose_models_they_are() {
    let v: Value = serde_json::from_str(&fixture("models.json")).unwrap();
    let m = local::omlx(&v).unwrap();
    assert_eq!(m.len(), 2);
    assert!(local::omlx(&json!({"data": []})).unwrap().is_empty());
    assert!(local::omlx(&json!({"data": [{"id": "a", "owned_by": "vllm"}]})).is_err());
    assert!(local::omlx(&json!({"models": []})).is_err());
    // Odd entries are skipped, never a panic: no id, an empty id, a
    // negative or non-number context.
    let odd = json!({"data": [
        {"owned_by": "omlx"},
        {"id": "", "owned_by": "omlx"},
        {"id": "neg", "owned_by": "omlx", "max_model_len": -5},
        {"id": "str", "owned_by": "omlx", "max_model_len": "big"},
        {"id": "ünï", "owned_by": "omlx", "model_type": "LLM"},
    ]});
    let m = local::omlx(&odd).unwrap();
    let ids: Vec<&str> = m.iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["neg", "str", "ünï"]);
    assert!(m.iter().all(|e| e.get("context").is_none()));
    // Regression (review): a whole float is a context too; a fraction,
    // zero or a negative isn't.
    let floats = json!({"data": [
        {"id": "f", "owned_by": "omlx", "max_model_len": 32768.0},
        {"id": "half", "owned_by": "omlx", "max_model_len": 1.5},
        {"id": "zero", "owned_by": "omlx", "max_model_len": 0.0},
        {"id": "neg", "owned_by": "omlx", "max_model_len": -2.0},
        {"id": "huge", "owned_by": "omlx", "max_model_len": 1e300},
    ]});
    let m = local::omlx(&floats).unwrap();
    let ctx = |id: &str| {
        m.iter()
            .find(|e| e["id"] == id)
            .and_then(|e| e.get("context").cloned())
    };
    assert_eq!(ctx("f"), Some(json!(32768)));
    for id in ["half", "zero", "neg", "huge"] {
        assert_eq!(ctx(id), None, "{id}");
    }
    // Health bodies.
    assert!(local::is_omlx_health(fixture("health.json").as_bytes()));
    for not in [
        "",
        "{}",
        "[]",
        "not json",
        r#"{"status": "ok"}"#,
        r#"{"engine_pool": {}}"#,
    ] {
        assert!(!local::is_omlx_health(not.as_bytes()), "{not:?}");
    }
}

// ---------------------------------------------------------------------------
// The port dialog's answers.

#[test]
fn ports_and_host_ports_become_base_urls() {
    let ok = [
        ("8000", "http://127.0.0.1:8000/v1"),
        (" 8001 ", "http://127.0.0.1:8001/v1"),
        ("1", "http://127.0.0.1:1/v1"),
        ("65535", "http://127.0.0.1:65535/v1"),
        ("studio.local:8000", "http://studio.local:8000/v1"),
        ("192.168.1.20:8000", "http://192.168.1.20:8000/v1"),
        ("[::1]:8000", "http://[::1]:8000/v1"),
        ("Studio.Local:8000", "http://Studio.Local:8000/v1"),
        ("a-b.c:80", "http://a-b.c:80/v1"),
        ("[fe80::1]:8000", "http://[fe80::1]:8000/v1"),
    ];
    for (typed, want) in ok {
        assert_eq!(
            local::base_from_port(typed).as_deref(),
            Ok(want),
            "{typed:?}"
        );
    }
    for bad in [
        "",
        "  ",
        "0",
        "65536",
        "99999999999",
        "-1",
        "abc",
        "80a",
        "host:",
        ":8000",
        "a b:8000",
        "host/x:8000",
        "8000/../x",
        "http://x:8000",
        "h@st:80",
        "ünï:80",
        // Regressions (review): not hosts, or IPv6 without brackets.
        "-:80",
        "-a:80",
        "a-:80",
        "a..b:80",
        ".a:80",
        "[[::1]]:80",
        "::1:8000",
        "fe80::1:8000",
        "[::1]",
        "[::1",
        "[::1]8000",
        "[nothost]:80",
        "999.1.1.1:80",
        "+80",
        "a_b:80",
    ] {
        assert!(local::base_from_port(bad).is_err(), "{bad:?}");
    }
    // The errors say what to do.
    let e = |t: &str| local::base_from_port(t).unwrap_err();
    assert!(e("::1:8000").contains("brackets"), "{}", e("::1:8000"));
    assert!(e("[::1]").contains("add the port"), "{}", e("[::1]"));
    assert!(
        e("a..b:80").contains("isn't a host name"),
        "{}",
        e("a..b:80")
    );
}

#[test]
fn port_answers_never_make_anything_but_an_http_base_url() {
    // A bounded property check over random printable input.
    let mut seed: u32 = 0x2545_f491;
    let alphabet: Vec<char> = "0123456789:.[]/@ -abcxyzé#?%".chars().collect();
    for _ in 0..5000 {
        let len = (seed % 16) as usize;
        let mut s = String::new();
        for _ in 0..len {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            s.push(alphabet[(seed as usize) % alphabet.len()]);
        }
        if let Ok(u) = local::base_from_port(&s) {
            let p = reqwest::Url::parse(&u).unwrap();
            assert_eq!(p.scheme(), "http", "{s:?}");
            assert_eq!(p.path(), "/v1", "{s:?}");
            assert!(p.query().is_none() && p.fragment().is_none(), "{s:?}");
            assert!(p.username().is_empty() && p.password().is_none(), "{s:?}");
            assert!(p.port_or_known_default().is_some_and(|n| n >= 1), "{s:?}");
        }
    }
}

// ---------------------------------------------------------------------------
// Saving the address in the global config.

#[test]
fn the_address_is_saved_in_the_global_config_keeping_everything_else() {
    let url = "http://127.0.0.1:8001/v1";
    let read =
        |t: &str| -> Value { serde_json::from_str(&telchar_core::config::strip_jsonc(t)).unwrap() };
    // No file yet.
    let t = local::set_base_url_text("", "omlx", url).unwrap();
    assert_eq!(read(&t)["providers"]["omlx"]["settings"]["baseURL"], url);
    // Comments, other providers and settings kept; only the URL changes.
    let before = r#"{
  // my setup
  "model": "omlx/test-model",
  "providers": {
    "groq": {"env": ["X"]}, /* keep */
    "omlx": {"name": "Studio", "settings": {"baseUrl": "http://127.0.0.1:8000/v1", "apiKey": "{env:K}"}}
  }
}"#;
    let t = local::set_base_url_text(before, "omlx", url).unwrap();
    assert!(t.contains("// my setup") && t.contains("/* keep */"), "{t}");
    let v = read(&t);
    assert_eq!(v["providers"]["omlx"]["settings"]["baseUrl"], url);
    assert!(v["providers"]["omlx"]["settings"].get("baseURL").is_none());
    assert_eq!(v["providers"]["omlx"]["settings"]["apiKey"], "{env:K}");
    assert_eq!(v["providers"]["omlx"]["name"], "Studio");
    assert_eq!(v["providers"]["groq"]["env"][0], "X");
    assert_eq!(v["model"], "omlx/test-model");
    // Missing levels are added: providers, the entry, its settings.
    for before in [
        "{}",
        r#"{"model": "a/b"}"#,
        r#"{"providers": {}}"#,
        r#"{"providers": {"omlx": {}}}"#,
        r#"{"providers": {"omlx": {"settings": {}}}}"#,
        r#"{"providers": {"omlx": {"settings": {"apiKey": "k"}}}}"#,
    ] {
        let t = local::set_base_url_text(before, "omlx", url).unwrap();
        assert_eq!(
            read(&t)["providers"]["omlx"]["settings"]["baseURL"],
            url,
            "{before}"
        );
    }
    // What isn't an object is refused, not overwritten.
    for bad in [
        "[]",
        r#"{"providers": []}"#,
        r#"{"providers": {"omlx": "x"}}"#,
        r#"{"providers": {"omlx": {"settings": 1}}}"#,
        r#"{"providers": {"#,
    ] {
        assert!(local::set_base_url_text(bad, "omlx", url).is_err(), "{bad}");
    }
    // Odd ids and URLs are quoted, never break out of their string.
    for (id, u) in [
        ("o\"mlx", "http://h:1/v1"),
        ("ünï", "http://h:1/v1\"}, \"x\": {\""),
        ("a\\b", "http://h:1/v1"),
    ] {
        let t = local::set_base_url_text(r#"{"model": "m"}"#, id, u).unwrap();
        let v = read(&t);
        assert_eq!(v["providers"][id]["settings"]["baseURL"], u);
        assert_eq!(v.as_object().unwrap().len(), 2, "{t}");
    }
}

#[tokio::test]
async fn saving_writes_only_the_global_file() {
    let _g = isolated().await;
    let d = tempfile::tempdir().unwrap();
    let file = local::save_base_url(d.path(), "omlx", "http://127.0.0.1:8001/v1").unwrap();
    assert_eq!(file, d.path().join("telchar.json"));
    let again = local::save_base_url(d.path(), "omlx", "http://127.0.0.1:8001/v1").unwrap();
    assert_eq!(again, file);
    // A telchar.jsonc there is the one changed.
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("telchar.jsonc"), "{\n  // mine\n}\n").unwrap();
    let file = local::save_base_url(d.path(), "omlx", "http://127.0.0.1:8001/v1").unwrap();
    assert_eq!(file, d.path().join("telchar.jsonc"));
    let t = std::fs::read_to_string(&file).unwrap();
    assert!(t.contains("// mine") && t.contains("8001"), "{t}");
    // Saved, it's what the provider uses next time, over the built-in.
    let v: Value = serde_json::from_str(&telchar_core::config::strip_jsonc(&t)).unwrap();
    let c = config(v);
    let p = c.provider("omlx").unwrap();
    assert_eq!(
        p.settings.base_url.as_deref(),
        Some("http://127.0.0.1:8001/v1")
    );
    assert!(p.env.is_empty(), "no key variable: {:?}", p.env);
}

// ---------------------------------------------------------------------------
// A session on oMLX.

fn session(dir: &Path, base: &str, extra: Value) -> Session {
    support::isolate();
    let mut v = json!({
        "model": "omlx/test-model", "snapshots": false, "title": false,
        "providers": {"omlx": {"settings": {"baseURL": base, "apiKey": KEY},
                               "models": {"test-model": {}}}},
    });
    telchar_core::config::merge(&mut v, extra);
    let l = Loaded {
        config: serde_json::from_value::<Config>(v).unwrap(),
        files: vec![],
        root: dir.to_path_buf(),
        ..Default::default()
    };
    Session::new(
        &l,
        dir.to_path_buf(),
        Options {
            agent: None,
            model: None,
            resume: None,
            title: None,
            parent: None,
            id: None,
            questioner: None,
            mcp: None,
        },
        Arc::new(Fixed(Reply::Reject(None))),
        None,
    )
    .unwrap()
}

fn chats(s: &Fake) -> Vec<Req> {
    s.seen()
        .into_iter()
        .filter(|r| r.path == "/v1/chat/completions")
        .collect()
}

fn last_text(s: &Session) -> String {
    s.messages
        .iter()
        .rev()
        .find(|m| m.role == telchar_ai::Role::Assistant)
        .map(|m| {
            m.parts
                .iter()
                .filter_map(|p| match p {
                    telchar_ai::Part::Text(t) => Some(t.text.as_str()),
                    _ => None,
                })
                .collect::<String>()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_streams_text_with_usage_and_the_key() {
    let _g = isolated().await;
    let dir = tempfile::tempdir().unwrap();
    let s = serve(omlx_handler()).await;
    let mut sess = session(dir.path(), &s.base(), json!({}));
    sess.prompt("Say hello", &mut Quiet).await.unwrap();
    assert_eq!(last_text(&sess), "Hello from oMLX.");
    assert_eq!(sess.usage.output, 5);
    assert!(
        sess.usage.input + sess.usage.cache_read >= 1200,
        "{:?}",
        sess.usage
    );
    let c = chats(&s);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].authorization.as_deref(), Some("Bearer test-omlx-key"));
    assert_eq!(c[0].body["stream"], true);
    assert_eq!(c[0].body["stream_options"]["include_usage"], true);
    assert_eq!(c[0].body["model"], "test-model");
    // A local server: no prompt-cache fields it doesn't need.
    assert!(c[0].body.get("prompt_cache_key").is_none(), "{}", c[0].body);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_call_runs_and_the_turn_continues() {
    let _g = isolated().await;
    let dir = tempfile::tempdir().unwrap();
    let s = serve(omlx_handler()).await;
    let mut sess = session(dir.path(), &s.base(), json!({}));
    sess.prompt("Please use a tool", &mut Quiet).await.unwrap();
    let c = chats(&s);
    assert_eq!(c.len(), 2, "the call, then the answer after its result");
    let msgs = c[1].body["messages"].as_array().unwrap();
    let call = msgs
        .iter()
        .find_map(|m| m["tool_calls"].as_array().and_then(|t| t.first()).cloned())
        .expect("the call is sent back");
    assert_eq!(call["id"], "call_0");
    assert_eq!(call["function"]["name"], "no_such_tool");
    let args: Value =
        serde_json::from_str(call["function"]["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(args, json!({"path": "README.md"}));
    let result = msgs.iter().find(|m| m["role"] == "tool").unwrap();
    assert_eq!(result["tool_call_id"], "call_0");
    assert_eq!(last_text(&sess), "Hello from oMLX.");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_key_fails_the_turn_with_omlxs_message() {
    let _g = isolated().await;
    let dir = tempfile::tempdir().unwrap();
    let s = serve(omlx_handler()).await;
    let mut sess = session(
        dir.path(),
        &s.base(),
        json!({"providers": {"omlx": {"settings": {"apiKey": "wrong-key"}}}}),
    );
    let e = sess.prompt("Say hello", &mut Quiet).await.unwrap_err();
    let text = format!("{e:#}");
    assert!(
        text.contains("Invalid API key") || text.contains("401"),
        "{text}"
    );
    assert_eq!(chats(&s).len(), 1, "an auth failure isn't retried");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_server_is_tried_again() {
    let _g = isolated().await;
    let dir = tempfile::tempdir().unwrap();
    let ok = omlx_handler();
    let chat_calls = Arc::new(Mutex::new(0usize));
    let calls = chat_calls.clone();
    let s = serve(Arc::new(move |r, n| {
        if r.path == "/v1/chat/completions" {
            let mut c = calls.lock().unwrap();
            *c += 1;
            if *c == 1 {
                return (
                    503,
                    vec![("retry-after", "1".into())],
                    "application/json",
                    fixture("busy.json"),
                );
            }
        }
        ok(r, n)
    }))
    .await;
    let mut sess = session(dir.path(), &s.base(), json!({}));
    sess.prompt("Say hello", &mut Quiet).await.unwrap();
    assert_eq!(last_text(&sess), "Hello from oMLX.");
    assert_eq!(*chat_calls.lock().unwrap(), 2);
}

// ---------------------------------------------------------------------------
// Saying why a key was refused.

/// A key long enough to show its last four characters.
const SAVED: &str = "sk-saved-key-0000Hlub";

#[tokio::test]
async fn a_refusal_names_the_server_its_reason_the_key_and_where_the_right_one_is() {
    let _g = isolated().await;
    let s = serve(omlx_handler()).await;
    let at = s.origin.trim_start_matches("http://").to_string();
    let c = omlx_at(&s.base(), json!({}));
    // No key: the server's own reason, and where the key lives.
    let (p, reason) = local::connect_with_reason(&c, &live::file(), "omlx", &s.base(), None).await;
    assert_eq!(p, Probe::NeedsKey);
    assert_eq!(reason.as_deref(), Some("API key required"));
    let m = local::refusal(&c, "omlx", &s.base(), false, reason.as_deref());
    assert_eq!(
        m,
        format!("oMLX (local) at {at} wants an API key: API key required. Use the API key from this machine's oMLX settings (oMLX app → Settings, or ~/.omlx/settings.json auth.api_key); a key from another machine's oMLX won't work here.")
    );
    // A saved key that's wrong (another machine's).
    telchar_core::auth::set_in(&telchar_core::paths::auth_file(), "omlx", SAVED).unwrap();
    let key = c.provider_key("omlx", &c.provider("omlx").unwrap());
    let (p, reason) =
        local::connect_with_reason(&c, &live::file(), "omlx", &s.base(), key.as_deref()).await;
    assert_eq!(p, Probe::NeedsKey);
    assert_eq!(reason.as_deref(), Some("Invalid API key"));
    let m = local::refusal(&c, "omlx", &s.base(), true, reason.as_deref());
    assert!(
        m.starts_with(&format!("oMLX (local) at {at} rejected the saved key (…Hlub): Invalid API key. Use the API key from this machine's oMLX settings")),
        "{m}"
    );
    assert!(!m.contains(SAVED) && !m.contains("wins over"), "{m}");
    // No variable is read for oMLX: the saved key is what's sent.
    std::env::set_var("OMLX_API_KEY", "garbage-from-the-environment");
    let m = local::refusal(&c, "omlx", &s.base(), true, Some("Invalid API key"));
    assert!(m.contains("rejected the saved key (…Hlub)"), "{m}");
    assert!(!m.contains("OMLX_API_KEY") && !m.contains("garbage"), "{m}");
    assert_eq!(
        c.provider_key("omlx", &c.provider("omlx").unwrap())
            .as_deref(),
        Some(SAVED)
    );
    std::env::remove_var("OMLX_API_KEY");
    // Config's key, likewise; a short key shows no characters.
    let c2 = omlx_at(
        &s.base(),
        json!({"providers": {"omlx": {"settings": {"apiKey": "short"}}}}),
    );
    let m = local::refusal(&c2, "omlx", &s.base(), true, None);
    assert!(
        m.contains("rejected the key in settings.apiKey (…). Use"),
        "{m}"
    );
    assert!(!m.contains("short"), "{m}");
    telchar_core::auth::remove_in(&telchar_core::paths::auth_file(), "omlx").ok();
}

#[test]
fn a_refusal_elsewhere_or_from_another_server_says_so() {
    let c = omlx_at("http://192.168.1.20:8000/v1", json!({}));
    let m = local::refusal(&c, "omlx", "http://192.168.1.20:8000/v1", false, None);
    assert!(
        m.contains("on 192.168.1.20:8000's machine") && !m.contains("this machine"),
        "{m}"
    );
    // Not oMLX: no oMLX path.
    let c = config(
        json!({"providers": {"lmstudio": {"settings": {"baseURL": "http://127.0.0.1:1234/v1"}}}}),
    );
    let m = local::refusal(
        &c,
        "lmstudio",
        "http://127.0.0.1:1234/v1",
        false,
        Some("Unauthorized"),
    );
    assert_eq!(
        m,
        "LM Studio (local) at 127.0.0.1:1234 wants an API key: Unauthorized. Use the API key that server was started with."
    );
}

#[tokio::test]
async fn an_http_error_says_its_status_once_with_the_servers_reason() {
    let _g = isolated().await;
    let s = serve(omlx_handler()).await;
    let d = tempfile::tempdir().unwrap();
    let e = local::refresh(
        &reqwest::Client::new(),
        &d.path().join("live.json"),
        "omlx",
        Kind::Omlx,
        &s.base(),
        Some("wrong"),
    )
    .await
    .unwrap_err();
    let text = format!("{e:#}");
    assert_eq!(text.matches("HTTP 401").count(), 1, "{text}");
    assert!(
        text.contains("/v1/models: HTTP 401: Invalid API key"),
        "{text}"
    );
    assert!(!text.contains("wrong"), "{text}");
    let st = local::refused(&e).unwrap();
    assert_eq!(
        (st.code, st.reason.as_deref()),
        (401, Some("Invalid API key"))
    );
}

#[test]
fn reasons_are_read_from_the_usual_error_bodies_and_kept_printable() {
    let r = |b: &str| local::reason_of(b.as_bytes());
    assert_eq!(
        r(&fixture("invalid-key.json")).as_deref(),
        Some("Invalid API key")
    );
    assert_eq!(
        r(r#"{"error": "Unauthorized"}"#).as_deref(),
        Some("Unauthorized")
    );
    assert_eq!(
        r(r#"{"detail": "Not authenticated"}"#).as_deref(),
        Some("Not authenticated")
    );
    assert_eq!(r(r#"{"message": "nope"}"#).as_deref(), Some("nope"));
    for none in [
        "",
        "not json",
        "{}",
        r#"{"error": {"message": "  "}}"#,
        r#"{"error": 5}"#,
    ] {
        assert_eq!(r(none), None, "{none:?}");
    }
    let odd = r("{\"error\": {\"message\": \"bad\\u001b[2J key\\u202e\"}}").unwrap();
    assert_eq!(odd, "bad[2J key");
    let long = r(&json!({"error": {"message": "x".repeat(10_000)}}).to_string()).unwrap();
    assert_eq!(long.chars().count(), 200);
}

/// The key entered in Telchar is the only one: saved in the auth store,
/// read again on every probe (a key saved by another process is used at
/// once), never from a variable.
#[tokio::test]
async fn the_saved_key_is_read_again_on_every_probe_and_no_variable_is() {
    let _g = isolated().await;
    let s = serve(omlx_handler()).await;
    let c = omlx_at(&s.base(), json!({}));
    let file = telchar_core::paths::auth_file();
    std::env::set_var("OMLX_API_KEY", KEY);
    let key = || c.provider_key("omlx", &c.provider("omlx").unwrap());
    telchar_core::auth::remove_in(&file, "omlx").ok();
    assert_eq!(key(), None, "the variable is never read");
    // Another process saves a wrong key, then the right one: each probe
    // sends what's saved now.
    telchar_core::auth::set_in(&file, "omlx", "sk-wrong-key-0000").unwrap();
    let found = local::discover_providers(&c, &live::file(), &["omlx".into()]).await;
    assert!(found.is_empty());
    assert_eq!(local::probe("omlx"), Some(Probe::NeedsKey));
    telchar_core::auth::set_in(&file, "omlx", KEY).unwrap();
    let found = local::discover_providers(&c, &live::file(), &["omlx".into()]).await;
    assert_eq!(found, ["omlx"]);
    let sent: Vec<Option<String>> = s
        .seen()
        .into_iter()
        .filter(|r| r.path == "/v1/models")
        .map(|r| r.authorization)
        .collect();
    assert_eq!(
        sent,
        [
            Some("Bearer sk-wrong-key-0000".to_string()),
            Some(format!("Bearer {KEY}"))
        ]
    );
    // The auth store is private to the user.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    std::env::remove_var("OMLX_API_KEY");
    telchar_core::auth::remove_in(&file, "omlx").ok();
}

#[test]
fn omlx_always_offers_a_key_entry() {
    let c = config(json!({}));
    let d = tempfile::tempdir().unwrap();
    let choices = telchar_core::providers::signin::choices(
        &c,
        &d.path().join("auth.json"),
        &telchar_core::providers::process_env(),
    );
    let o = choices.iter().find(|ch| ch.id == "omlx").expect("offered");
    assert!(o
        .methods
        .iter()
        .any(|m| m.kind == telchar_core::providers::signin::Kind::Key));
}

/// Regression (maintainer's first run): oMLX's 507 (the model doesn't fit
/// in memory) was retried with the raw JSON shown. The turn fails at once
/// with the server's words.
#[tokio::test(flavor = "multi_thread")]
async fn a_model_that_does_not_fit_fails_at_once_in_plain_words() {
    let _g = isolated().await;
    let dir = tempfile::tempdir().unwrap();
    let ok = omlx_handler();
    let s = serve(Arc::new(move |r, n| {
        if r.path == "/v1/chat/completions" {
            return json_answer(
                507,
                r#"{"error":{"message":"Model 'test-model' (42.30GB) does not fit under the dynamic memory ceiling (12.51GB). Close other apps and retry.","type":"server_error","param":null,"code":null}}"#.into(),
            );
        }
        ok(r, n)
    }))
    .await;
    let mut sess = session(dir.path(), &s.base(), json!({}));
    let started = std::time::Instant::now();
    let e = sess.prompt("Say hello", &mut Quiet).await.unwrap_err();
    let text = format!("{e:#}");
    assert!(text.contains("can't load this model"), "{text}");
    assert!(
        text.contains("HTTP 507: Model 'test-model' (42.30GB) does not fit under the dynamic memory ceiling (12.51GB)."),
        "{text}"
    );
    assert!(
        !text.contains("server_error") && !text.contains("{\""),
        "{text}"
    );
    assert_eq!(chats(&s).len(), 1, "not retried");
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
}
