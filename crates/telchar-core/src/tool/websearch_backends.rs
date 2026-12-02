//! The backends behind the local `websearch` tool (D86), none of which
//! needs an account: your SearXNG, Exa and Parallel (keyless hosted search
//! APIs reached over MCP, as OpenCode reaches them), DuckDuckGo (its HTML
//! results page, then its Lite page) and Wikipedia's search API.
//!
//! In a chain ([`super::Mode::Auto`], or the provider mode on a model with
//! no search of its own) each is tried until one gives results: a rate
//! limit, a quota, a CAPTCHA page, an MCP tool error or a page that no
//! longer looks like results moves on to the next, and a backend that was
//! rate limited is skipped for [`COOLDOWN`] (in memory only). A key the
//! user supplied that the service refuses is reported, never skipped
//! silently. A backend chosen on its own is the only one tried.
//!
//! Requests use `webfetch`'s client and conventions: its User-Agent (which
//! names Telchar, nothing about the user), no automatic redirects (each
//! hop checked as `webfetch` checks it), bounded bodies and timeouts.

use super::{parse as parse_searxng, Hit, Mode, WebSearchConfig};
use crate::tool::webfetch::{self, Reach};
use crate::tool::Ctx;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a rate-limited backend is skipped in a chain.
pub const COOLDOWN: Duration = Duration::from_secs(15 * 60);
/// The most an MCP backend's reply may be (OpenCode's limit).
pub const MAX_MCP_BYTES: usize = 256 * 1024;
/// The most a results page may be.
pub const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;
const MCP_TIMEOUT: Duration = Duration::from_secs(25);
const PAGE_TIMEOUT: Duration = Duration::from_secs(20);

/// One search service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Backend {
    Searxng,
    Exa,
    Parallel,
    DuckDuckGo,
    Wikipedia,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Backend::Searxng => "SearXNG",
            Backend::Exa => "Exa",
            Backend::Parallel => "Parallel",
            Backend::DuckDuckGo => "DuckDuckGo",
            Backend::Wikipedia => "Wikipedia",
        }
    }
}

/// The backends `mode` tries, in order (`searxng`: whether
/// `websearch.url` is set).
pub fn order(mode: Mode, searxng: bool) -> Vec<Backend> {
    match mode {
        Mode::Provider | Mode::Auto => {
            let mut v = Vec::new();
            if searxng {
                v.push(Backend::Searxng);
            }
            v.extend([
                Backend::Exa,
                Backend::Parallel,
                Backend::DuckDuckGo,
                Backend::Wikipedia,
            ]);
            v
        }
        Mode::Exa => vec![Backend::Exa],
        Mode::Parallel => vec![Backend::Parallel],
        Mode::Duckduckgo => vec![Backend::DuckDuckGo],
        Mode::Wikipedia => vec![Backend::Wikipedia],
        Mode::Searxng => vec![Backend::Searxng],
        Mode::Off => vec![],
    }
}

/// Where the hosted backends are (tests point them at local servers).
#[derive(Debug, Clone, PartialEq)]
pub struct Endpoints {
    pub exa: String,
    pub parallel: String,
    pub ddg_html: String,
    pub ddg_lite: String,
    pub wikipedia: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints {
            exa: "https://mcp.exa.ai/mcp".into(),
            parallel: "https://search.parallel.ai/mcp".into(),
            ddg_html: "https://html.duckduckgo.com/html/".into(),
            ddg_lite: "https://lite.duckduckgo.com/lite/".into(),
            wikipedia: "https://en.wikipedia.org/w/api.php".into(),
        }
    }
}

/// Optional keys for the hosted backends; none is needed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Keys {
    /// `EXA_API_KEY`, sent as `exaApiKey` in the URL (as OpenCode does).
    pub exa: Option<String>,
    /// `PARALLEL_API_KEY`, sent as a bearer token.
    pub parallel: Option<String>,
}

impl Keys {
    pub fn from_env() -> Keys {
        Keys::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Keys {
        let key = |k: &str| {
            get(k)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        Keys {
            exa: key("EXA_API_KEY"),
            parallel: key("PARALLEL_API_KEY"),
        }
    }
}

/// When each backend was last rate limited.
#[derive(Debug, Default)]
pub struct Cooldown(Mutex<HashMap<Backend, Instant>>);

impl Cooldown {
    pub fn new() -> Cooldown {
        Cooldown::default()
    }

    /// The process's own record.
    pub fn global() -> &'static Cooldown {
        static G: std::sync::LazyLock<Cooldown> = std::sync::LazyLock::new(Cooldown::new);
        &G
    }

    pub fn cooling(&self, b: Backend) -> bool {
        self.cooling_at(b, Instant::now())
    }

    pub fn cooling_at(&self, b: Backend, now: Instant) -> bool {
        self.0
            .lock()
            .ok()
            .and_then(|m| m.get(&b).copied())
            .is_some_and(|at| now.saturating_duration_since(at) < COOLDOWN)
    }

    pub fn rest_at(&self, b: Backend, now: Instant) {
        if let Ok(mut m) = self.0.lock() {
            m.insert(b, now);
        }
    }
}

/// Why a backend gave nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// Move on to the next backend.
    Skip(String),
    /// Rate limited, out of quota or blocked: move on, and skip it for
    /// [`COOLDOWN`] in a chain.
    Limited(String),
    /// A key the user supplied was refused: reported.
    Auth(String),
}

impl Failure {
    fn why(&self) -> &str {
        match self {
            Failure::Skip(w) | Failure::Limited(w) | Failure::Auth(w) => w,
        }
    }
}

/// A search's answer: the backend that answered (`None` when none had
/// results), its results, and notes for the model (a refused key).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Answer {
    pub backend: Option<Backend>,
    pub hits: Vec<Hit>,
    pub notes: Vec<String>,
}

/// One search, approved.
pub struct Search<'a> {
    pub ctx: &'a Ctx<'a>,
    pub cfg: &'a WebSearchConfig,
    pub query: &'a str,
    pub limit: usize,
    pub endpoints: &'a Endpoints,
    pub keys: &'a Keys,
}

/// Search with the backends in `order`: in a `chain`, each until one gives
/// results (skipping those cooling down); otherwise the first only.
pub async fn run(
    s: &Search<'_>,
    order: &[Backend],
    chain: bool,
    cooldown: &Cooldown,
) -> Result<Answer, String> {
    let mut tried: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut answered_empty = false;
    for &b in order {
        if chain && cooldown.cooling(b) {
            tried.push(format!("{} (skipped: rate limited recently)", b.name()));
            continue;
        }
        match one(s, b).await {
            Ok(mut hits) if !hits.is_empty() => {
                hits.truncate(s.limit);
                return Ok(Answer {
                    backend: Some(b),
                    hits,
                    notes,
                });
            }
            Ok(_) => {
                answered_empty = true;
                tried.push(format!("{} (no results)", b.name()));
            }
            Err(f) => {
                if let Failure::Limited(_) = f {
                    cooldown.rest_at(b, Instant::now());
                }
                if !chain {
                    return Err(f.why().to_string());
                }
                if let Failure::Auth(w) = &f {
                    notes.push(w.clone());
                }
                tried.push(format!("{} ({})", b.name(), f.why()));
            }
        }
    }
    if answered_empty {
        return Ok(Answer {
            backend: None,
            hits: vec![],
            notes,
        });
    }
    Err(format!(
        "Web search failed: no search service answered. Tried {}.",
        tried.join(", ")
    ))
}

async fn one(s: &Search<'_>, b: Backend) -> Result<Vec<Hit>, Failure> {
    match b {
        Backend::Searxng => searxng(s).await,
        Backend::Exa => exa(s).await,
        Backend::Parallel => parallel(s).await,
        Backend::DuckDuckGo => duckduckgo(s).await,
        Backend::Wikipedia => wikipedia(s).await,
    }
}

/// The request error without its URL (which may carry a key).
fn plain(e: reqwest::Error) -> String {
    if e.is_timeout() {
        return "timed out".into();
    }
    e.without_url().to_string()
}

async fn body_capped(resp: reqwest::Response, max: usize) -> Result<String, Failure> {
    if resp.content_length().is_some_and(|n| n > max as u64) {
        return Err(Failure::Skip(format!("the reply is over {max} bytes")));
    }
    let mut body = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| Failure::Skip(plain(e)))?;
        if body.len() + chunk.len() > max {
            return Err(Failure::Skip(format!("the reply is over {max} bytes")));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

// ---------------------------------------------------------------------------
// SearXNG (unchanged behaviour)
// ---------------------------------------------------------------------------

async fn searxng(s: &Search<'_>) -> Result<Vec<Hit>, Failure> {
    let query = s.query;
    let base = s
        .cfg
        .url
        .as_deref()
        .unwrap_or("")
        .trim()
        .trim_end_matches('/');
    let mut params = vec![("q", query.to_string()), ("format", "json".to_string())];
    if let Some(e) = &s.cfg.engines {
        params.push(("engines", e.clone()));
    }
    let resp = s
        .ctx
        .client
        .get(format!("{base}/search"))
        .query(&params)
        .header("User-Agent", concat!("telchar/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(|e| Failure::Skip(format!("Unable to search the web for {query}: {e}")))?;
    match resp.status().as_u16() {
        200 => {}
        403 => return Err(Failure::Skip("The SearXNG instance refused the JSON format. Enable it under search.formats (add json) in its settings.yml.".into())),
        429 => return Err(Failure::Limited("Web search rate limited (HTTP 429)".into())),
        st => return Err(Failure::Skip(format!("Unable to search the web for {query}: HTTP {st}"))),
    }
    let v: Value = resp
        .json()
        .await
        .map_err(|e| Failure::Skip(format!("Unable to read search results: {e}")))?;
    Ok(parse_searxng(&v))
}

// ---------------------------------------------------------------------------
// MCP backends: Exa and Parallel
// ---------------------------------------------------------------------------

/// The `result` of a JSON-RPC reply to a direct `tools/call`, sent as JSON
/// or as server-sent events (OpenCode's `parseResponse`): only a message
/// with an id and no method answers the call; notifications and requests
/// ahead of it are passed over. `Ok(None)` when no answer is in `body`.
pub fn parse_mcp(body: &str) -> Result<Option<Value>, String> {
    let parse = |payload: &str| -> Result<Option<Value>, String> {
        let t = payload.trim();
        if !t.starts_with('{') {
            return Ok(None);
        }
        let Ok(Value::Object(m)) = serde_json::from_str::<Value>(t) else {
            return Ok(None);
        };
        if !m.contains_key("id") || m.contains_key("method") {
            return Ok(None);
        }
        if let Some(e) = m.get("error").and_then(Value::as_object) {
            return Err(e
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("MCP request failed")
                .to_string());
        }
        Ok(m.get("result").cloned())
    };
    if let Some(v) = parse(body)? {
        return Ok(Some(v));
    }
    for line in body.lines() {
        if let Some(data) = line.strip_prefix("data: ") {
            if let Some(v) = parse(data)? {
                return Ok(Some(v));
            }
        }
    }
    Ok(None)
}

/// Whether a failure's text reads like a rate limit or a used-up quota.
fn sounds_limited(s: &str) -> bool {
    let s = s.to_ascii_lowercase();
    [
        "rate limit",
        "rate-limit",
        "quota",
        "too many requests",
        "limit exceeded",
    ]
    .iter()
    .any(|w| s.contains(w))
}

/// Call MCP tool `tool` at `url` with `args` (a direct `tools/call`, as
/// OpenCode sends it). `key_var` names the user's key when one was sent.
async fn mcp_call(
    name: &str,
    url: &str,
    tool: &str,
    args: Value,
    bearer: Option<&str>,
    key_var: Option<&str>,
) -> Result<Value, Failure> {
    let client = webfetch::client(Reach::Any).map_err(Failure::Skip)?;
    let mut rb = client
        .post(url)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header("User-Agent", webfetch::USER_AGENT)
        .timeout(MCP_TIMEOUT)
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {"name": tool, "arguments": args}
            })
            .to_string(),
        );
    if let Some(k) = bearer {
        rb = rb.header("Authorization", format!("Bearer {k}"));
    }
    let resp = rb.send().await.map_err(|e| Failure::Skip(plain(e)))?;
    let status = resp.status().as_u16();
    match status {
        200..=299 => {}
        429 => return Err(Failure::Limited("rate limited (HTTP 429)".into())),
        402 => return Err(Failure::Limited("out of quota (HTTP 402)".into())),
        401 | 403 => {
            return Err(match key_var {
                Some(var) => Failure::Auth(format!(
                    "{name} refused the key in {var} (HTTP {status}); check it, or unset it to search without one"
                )),
                None => Failure::Skip(format!("refused (HTTP {status})")),
            })
        }
        _ => return Err(Failure::Skip(format!("HTTP {status}"))),
    }
    let body = body_capped(resp, MAX_MCP_BYTES).await?;
    let result = match parse_mcp(&body) {
        Ok(Some(r)) => r,
        Ok(None) => return Err(Failure::Skip("no answer in the reply".into())),
        Err(e) if sounds_limited(&e) => return Err(Failure::Limited(e)),
        Err(e) => return Err(Failure::Skip(e)),
    };
    // A tool failure (an exhausted keyless quota, say) is a 200 with
    // `isError`.
    if result["isError"].as_bool() == Some(true) {
        let text: Vec<&str> = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["text"].as_str())
            .collect();
        let text = if text.is_empty() {
            format!("{tool} returned an error")
        } else {
            text.join("\n").chars().take(300).collect()
        };
        return Err(Failure::Limited(text));
    }
    Ok(result)
}

fn web_url(s: &str) -> Option<String> {
    let u = reqwest::Url::parse(s.trim()).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| u.to_string())
}

fn non_empty(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|s| !s.is_empty() && *s != "N/A")
        .map(str::to_string)
}

/// Exa's text reply: blocks separated by `\n\n---\n\n`, each with `URL:`,
/// `Title:`, `Published:` (maybe `N/A`) and `Highlights:` or `Text:` lines.
pub fn parse_exa(text: &str) -> Vec<Hit> {
    text.split("\n\n---\n\n")
        .filter_map(|block| {
            let line = |k: &str| {
                block
                    .lines()
                    .find_map(|l| l.strip_prefix(k))
                    .and_then(|v| non_empty(Some(v)))
            };
            let url = web_url(&line("URL:")?)?;
            let lines: Vec<&str> = block.lines().collect();
            let content = lines.iter().enumerate().find_map(|(i, l)| {
                let rest = l
                    .strip_prefix("Highlights:")
                    .or_else(|| l.strip_prefix("Text:"))?;
                let mut c = rest.trim().to_string();
                for more in &lines[i + 1..] {
                    c.push('\n');
                    c.push_str(more);
                }
                non_empty(Some(&c))
            });
            Some(Hit {
                url,
                title: line("Title:"),
                content,
                published: line("Published:"),
            })
        })
        .collect()
}

/// Parallel's `structuredContent`: `{results: [{url, title?,
/// publish_date?, excerpts: [..]}], ...}`.
pub fn parse_parallel(v: &Value) -> Vec<Hit> {
    v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let url = web_url(r["url"].as_str()?)?;
            let excerpts: Vec<&str> = r["excerpts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            Some(Hit {
                url,
                title: non_empty(r["title"].as_str()),
                content: (!excerpts.is_empty()).then(|| excerpts.join("\n\n")),
                published: non_empty(r["publish_date"].as_str()),
            })
        })
        .collect()
}

async fn exa(s: &Search<'_>) -> Result<Vec<Hit>, Failure> {
    let mut url = reqwest::Url::parse(&s.endpoints.exa)
        .map_err(|e| Failure::Skip(format!("bad endpoint: {e}")))?;
    if let Some(k) = &s.keys.exa {
        url.query_pairs_mut().append_pair("exaApiKey", k);
    }
    let result = mcp_call(
        "Exa",
        url.as_str(),
        "web_search_exa",
        json!({"query": s.query, "numResults": s.limit}),
        None,
        s.keys.exa.as_ref().map(|_| "EXA_API_KEY"),
    )
    .await?;
    let text = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| c["text"].as_str().filter(|t| !t.is_empty()));
    Ok(text.map(parse_exa).unwrap_or_default())
}

async fn parallel(s: &Search<'_>) -> Result<Vec<Hit>, Failure> {
    let result = mcp_call(
        "Parallel",
        &s.endpoints.parallel,
        "web_search",
        json!({"objective": s.query, "search_queries": [s.query]}),
        s.keys.parallel.as_deref(),
        s.keys.parallel.as_ref().map(|_| "PARALLEL_API_KEY"),
    )
    .await?;
    if !result["structuredContent"].is_object() {
        return Err(Failure::Skip("the reply had no structured results".into()));
    }
    Ok(parse_parallel(&result["structuredContent"]))
}

// ---------------------------------------------------------------------------
// DuckDuckGo: the HTML page, then the Lite page
// ---------------------------------------------------------------------------

/// What a DuckDuckGo page held.
#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    Hits(Vec<Hit>),
    /// A results page saying there are none.
    NoResults,
    /// A CAPTCHA or "anomaly" page: DuckDuckGo is limiting this address.
    Blocked,
    /// Not a results page as we know it (the markup may have changed).
    Unrecognized,
}

/// The real address behind a DuckDuckGo result link: `/l/?uddg=` links are
/// decoded; other DuckDuckGo links (ads through `/y.js`, its own pages)
/// and anything but http(s) are dropped.
pub fn decode_ddg_link(href: &str) -> Option<String> {
    let base = reqwest::Url::parse("https://duckduckgo.com/").ok()?;
    let u = base.join(href.trim()).ok()?;
    let ddg = |u: &reqwest::Url| {
        u.host_str().is_some_and(|h| {
            let h = h.to_ascii_lowercase();
            h == "duckduckgo.com" || h.ends_with(".duckduckgo.com")
        })
    };
    let target = if ddg(&u) {
        if u.path().trim_end_matches('/') != "/l" {
            return None;
        }
        let (_, v) = u.query_pairs().find(|(k, _)| k == "uddg")?;
        reqwest::Url::parse(v.trim()).ok()?
    } else {
        u
    };
    if !matches!(target.scheme(), "http" | "https") || ddg(&target) {
        return None;
    }
    Some(target.to_string())
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Collects result links and snippets from either page.
struct Ddg {
    lite: bool,
    hits: Vec<Hit>,
    /// The result link being read: its address and text.
    link: Option<(String, String)>,
    /// The snippet being read: its tag, nesting and text.
    snippet: Option<(String, usize, String)>,
    /// Whether the last link read was kept (its snippet goes with it).
    open_hit: bool,
}

impl crate::tool::html_markdown::Handler for Ddg {
    fn open(&mut self, name: &str, attrs: &crate::tool::html_markdown::Attrs) {
        let get = |k: &str| {
            attrs
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.as_str())
                .unwrap_or("")
        };
        let class = get("class");
        let has = |c: &str| class.split_whitespace().any(|x| x == c);
        if let Some((tag, depth, _)) = &mut self.snippet {
            if tag == name {
                *depth += 1;
            }
            return;
        }
        if self.link.is_some() {
            return;
        }
        let (link_class, snippet_class) = if self.lite {
            ("result-link", "result-snippet")
        } else {
            ("result__a", "result__snippet")
        };
        if name == "a" && has(link_class) {
            self.link = Some((get("href").to_string(), String::new()));
        } else if has(snippet_class) {
            self.snippet = Some((name.to_string(), 1, String::new()));
        }
    }

    fn text(&mut self, text: &str) {
        if let Some((_, t)) = &mut self.link {
            t.push_str(text);
        } else if let Some((_, _, t)) = &mut self.snippet {
            t.push_str(text);
        }
    }

    fn close(&mut self, name: &str) {
        if name == "a" {
            if let Some((href, text)) = self.link.take() {
                self.open_hit = false;
                if let Some(url) = decode_ddg_link(&href) {
                    let title = collapse(&text);
                    self.hits.push(Hit {
                        url,
                        title: (!title.is_empty()).then_some(title),
                        content: None,
                        published: None,
                    });
                    self.open_hit = true;
                }
                return;
            }
        }
        let done = match &mut self.snippet {
            Some((tag, depth, _)) if tag == name => {
                *depth -= 1;
                *depth == 0
            }
            _ => false,
        };
        if done {
            let (_, _, text) = self.snippet.take().unwrap_or_default();
            let text = collapse(&text);
            if self.open_hit && !text.is_empty() {
                if let Some(h) = self.hits.last_mut() {
                    h.content = Some(text);
                }
            }
            self.open_hit = false;
        }
    }
}

fn blocked(html: &str) -> bool {
    let l = html.to_ascii_lowercase();
    [
        "anomaly-modal",
        "anomaly.js",
        "challenge-form",
        "bots use duckduckgo too",
        "please complete the following challenge",
    ]
    .iter()
    .any(|m| l.contains(m))
}

fn says_no_results(html: &str) -> bool {
    let l = html.to_ascii_lowercase();
    l.contains("class=\"no-results\"")
        || l.contains("no results.")
        || l.contains("no results found")
}

fn ddg_page(html: &str, lite: bool) -> Page {
    if blocked(html) {
        return Page::Blocked;
    }
    let mut h = Ddg {
        lite,
        hits: Vec::new(),
        link: None,
        snippet: None,
        open_hit: false,
    };
    crate::tool::html_markdown::parse(html, &mut h);
    // The same address twice (a result and its sitelink) once.
    let mut seen = std::collections::HashSet::new();
    h.hits.retain(|x| seen.insert(x.url.clone()));
    if !h.hits.is_empty() {
        Page::Hits(h.hits)
    } else if says_no_results(html) {
        Page::NoResults
    } else {
        Page::Unrecognized
    }
}

/// DuckDuckGo's HTML results page (`html.duckduckgo.com/html/`).
pub fn parse_ddg_html(html: &str) -> Page {
    ddg_page(html, false)
}

/// DuckDuckGo's Lite page (`lite.duckduckgo.com/lite/`).
pub fn parse_ddg_lite(html: &str) -> Page {
    ddg_page(html, true)
}

/// GET `base?params` as `webfetch` would, the body capped.
async fn get_page(
    s: &Search<'_>,
    base: &str,
    params: &[(&str, String)],
    accept: &str,
) -> Result<String, Failure> {
    let url = reqwest::Url::parse_with_params(base, params)
        .map_err(|e| Failure::Skip(format!("bad endpoint: {e}")))?;
    let fetch = async {
        let resp = webfetch::get_following(s.ctx, url.as_str(), |rb| {
            rb.header("User-Agent", webfetch::USER_AGENT)
                .header("Accept", accept)
                .header("Accept-Language", "en-US,en;q=0.9")
                .timeout(PAGE_TIMEOUT)
        })
        .await
        .map_err(Failure::Skip)?;
        match resp.status().as_u16() {
            200 => body_capped(resp, MAX_PAGE_BYTES).await,
            // DuckDuckGo answers 202 when it is limiting an address.
            st @ (202 | 403 | 429) => Err(Failure::Limited(format!("rate limited (HTTP {st})"))),
            st => Err(Failure::Skip(format!("HTTP {st}"))),
        }
    };
    tokio::time::timeout(PAGE_TIMEOUT, fetch)
        .await
        .unwrap_or_else(|_| Err(Failure::Skip("timed out".into())))
}

async fn ddg_one(s: &Search<'_>, base: &str, lite: bool) -> Result<Vec<Hit>, Failure> {
    let html = get_page(s, base, &[("q", s.query.to_string())], "text/html").await?;
    match ddg_page(&html, lite) {
        Page::Hits(h) => Ok(h),
        Page::NoResults => Ok(vec![]),
        Page::Blocked => Err(Failure::Limited("answered with a CAPTCHA page".into())),
        Page::Unrecognized => Err(Failure::Skip(
            "the page did not look like results (its markup may have changed)".into(),
        )),
    }
}

async fn duckduckgo(s: &Search<'_>) -> Result<Vec<Hit>, Failure> {
    let html = match ddg_one(s, &s.endpoints.ddg_html, false).await {
        Ok(h) => return Ok(h),
        Err(f) => f,
    };
    match ddg_one(s, &s.endpoints.ddg_lite, true).await {
        Ok(h) => Ok(h),
        Err(lite) => {
            let why = format!("HTML page: {}; Lite page: {}", html.why(), lite.why());
            Err(match (&html, &lite) {
                (Failure::Limited(_), Failure::Limited(_)) => Failure::Limited(why),
                _ => Failure::Skip(why),
            })
        }
    }
}

// ---------------------------------------------------------------------------
// Wikipedia
// ---------------------------------------------------------------------------

/// A Wikipedia article's address from its title.
pub fn wikipedia_url(title: &str) -> String {
    let mut out = String::from("https://en.wikipedia.org/wiki/");
    for b in title.trim().replace(' ', "_").bytes() {
        if b.is_ascii_alphanumeric() || b"-._~()!*',:/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Text of an HTML fragment (a Wikipedia snippet), whitespace collapsed.
fn fragment_text(html: &str) -> String {
    struct T(String);
    impl crate::tool::html_markdown::Handler for T {
        fn open(&mut self, _: &str, _: &crate::tool::html_markdown::Attrs) {}
        fn text(&mut self, t: &str) {
            self.0.push_str(t);
        }
        fn close(&mut self, _: &str) {}
    }
    let mut t = T(String::new());
    crate::tool::html_markdown::parse(html, &mut t);
    collapse(&t.0)
}

/// Wikipedia's search API reply (`list=search`): the articles found.
/// `Err` when the reply is not a search result.
pub fn parse_wikipedia(v: &Value) -> Result<Vec<Hit>, String> {
    if let Some(e) = v["error"]["info"].as_str() {
        return Err(e.chars().take(200).collect());
    }
    let list = v["query"]["search"]
        .as_array()
        .ok_or("the reply was not a search result")?;
    Ok(list
        .iter()
        .filter_map(|r| {
            let title = r["title"].as_str()?.trim();
            if title.is_empty() {
                return None;
            }
            let snippet = r["snippet"].as_str().map(fragment_text);
            Some(Hit {
                url: wikipedia_url(title),
                title: Some(title.to_string()),
                content: snippet.filter(|s| !s.is_empty()),
                published: None,
            })
        })
        .collect())
}

async fn wikipedia(s: &Search<'_>) -> Result<Vec<Hit>, Failure> {
    let params = [
        ("action", "query".to_string()),
        ("list", "search".to_string()),
        ("format", "json".to_string()),
        ("utf8", "1".to_string()),
        ("srlimit", s.limit.to_string()),
        ("srsearch", s.query.to_string()),
    ];
    let body = get_page(s, &s.endpoints.wikipedia, &params, "application/json").await?;
    let v: Value =
        serde_json::from_str(&body).map_err(|_| Failure::Skip("the reply was not JSON".into()))?;
    parse_wikipedia(&v).map_err(Failure::Skip)
}
