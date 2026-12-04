//! The phone's side of background sessions (D92, stage 4): starting a
//! session in an allowed folder, browsing those folders, reopening a
//! closed session and stopping a background one. The host decides (see
//! [`crate::host_ipc`]); the gateway passes the device's request on, grants
//! a session the phone started to that phone (the D81 amendment), waits
//! until the session is held, and audits each start, reopen, stop and
//! refusal.

use super::http::{Request, Response};
use super::routes::{Ctx, Reply};
use crate::host_ipc::{Refused, Req};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// The feature `GET /v1/machine` lists when the host can start sessions.
pub const FEATURE: &str = "sessions_host";

/// How the gateway asks the host.
pub trait Hosting: Send + Sync {
    fn call(&self, req: Req) -> Result<Value, Refused>;
}

/// The host at its folder, over its socket.
#[cfg(unix)]
pub struct Socket {
    pub dir: std::path::PathBuf,
}

#[cfg(unix)]
impl Hosting for Socket {
    fn call(&self, req: Req) -> Result<Value, Refused> {
        crate::host_ipc::call(&self.dir, &req, Duration::from_secs(15))
    }
}

/// Adds a grant on a session for the device asking: whether it has one
/// now. Its event streams get `session_granted`.
pub type GrantFn = Arc<dyn Fn(&str) -> bool + Send + Sync>;

fn error(r: &Refused) -> Response {
    Response::error(r.status, r.code, &r.message)
}

async fn ask(ctx: &Arc<Ctx>, req: Req) -> Result<Value, Refused> {
    let Some(h) = ctx.hosting.clone() else {
        return Err(Refused::new(
            "hosting_off",
            "this Telchar can't host background sessions",
        ));
    };
    tokio::task::spawn_blocking(move || h.call(req))
        .await
        .unwrap_or_else(|_| Err(Refused::new("host_failed", "asking the host failed")))
}

/// What `GET /v1/machine` adds when the host can start sessions: the
/// `hosting` object, or nothing (the feature's off).
pub async fn machine(ctx: &Arc<Ctx>) -> Option<Value> {
    let s = ask(ctx, Req::Status).await.ok()?;
    Some(json!({
        "folders": s["folders"],
        "limit": s["limit"],
        "running": s["running"],
        "model": s["model"],
        "agent": s["agent"],
    }))
}

/// `%XX` decoded, as UTF-8; `None` when it's malformed.
pub fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hex = s.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// A folder as the phone sends it: one line, not too long.
fn folder_arg(v: Option<&str>) -> Result<String, Response> {
    match v {
        Some(p) if !p.trim().is_empty() && p.len() <= 4096 && !p.contains('\0') => {
            Ok(p.to_string())
        }
        _ => Err(Response::error(
            400,
            "bad_request",
            "a folder is required (as `GET /v1/machine` shows them)",
        )),
    }
}

/// `GET /v1/hosting/folders?path=…`.
pub async fn folders(ctx: Arc<Ctx>, req: &Request) -> Reply {
    let path = match req.param("path").map(decode) {
        Some(Some(p)) => p,
        Some(None) => return Reply::Json(Response::error(400, "bad_request", "path is malformed")),
        None => String::new(),
    };
    let path = match folder_arg(Some(&path)) {
        Ok(p) => p,
        Err(e) => return Reply::Json(e),
    };
    match ask(&ctx, Req::Folders { path }).await {
        Ok(v) => {
            let mut out = json!({"path": v["path"], "folders": v["folders"]});
            if v["truncated"] == json!(true) {
                out["truncated"] = json!(true);
            }
            Reply::Json(Response::ok(out))
        }
        Err(r) => Reply::Json(error(&r)),
    }
}

/// The session as `GET /v1/sessions` lists it, once held.
fn listed(ctx: &Ctx, id: &str) -> Option<Value> {
    let h = ctx.owners.held(id)?;
    let mut v = super::routes::item(id, &h.info, h.busy, &h.kind);
    v["last_seq"] = h.info["history_seq"].as_i64().filter(|n| *n > 0).into();
    v["read_seq"] = Value::Null;
    Some(v)
}

/// Wait until `id` is held (its UI registered with the gateway).
async fn held(ctx: &Ctx, id: &str) -> Option<Value> {
    let start = tokio::time::Instant::now();
    loop {
        if let Some(v) = listed(ctx, id) {
            return Some(v);
        }
        if start.elapsed() >= ctx.start_wait {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn start_timeout() -> Response {
    Response::error(
        504,
        "start_timeout",
        "the session started but hasn't come up yet; it shows in the sessions list when it does",
    )
}

fn refused(ctx: &Ctx, session: Option<&str>, r: &Refused) -> Reply {
    (ctx.audit)("session_refused", session, Some(r.code));
    Reply::Json(error(r))
}

/// `POST /v1/sessions`: start a background session in an allowed folder,
/// granted to this device, with an optional first message.
pub async fn start(ctx: Arc<Ctx>, body: &[u8]) -> Reply {
    let o = match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(o)) => o,
        _ => {
            return Reply::Json(Response::error(
                400,
                "bad_request",
                "the body must be a JSON object",
            ))
        }
    };
    let directory = match folder_arg(o.get("directory").and_then(Value::as_str)) {
        Ok(d) => d,
        Err(e) => return Reply::Json(e),
    };
    // A first message is checked before anything starts.
    let first = match o.get("text") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) if t.trim().is_empty() => None,
        Some(Value::String(_)) => {
            let mut m = serde_json::Map::new();
            m.insert("text".into(), o["text"].clone());
            Some(Value::Object(m).to_string().into_bytes())
        }
        _ => return Reply::Json(Response::error(400, "bad_request", "text must be a string")),
    };
    let by = ctx.device_name.clone();
    let v = match ask(
        &ctx,
        Req::Start {
            directory: directory.clone(),
            by,
        },
    )
    .await
    {
        Ok(v) => v,
        Err(r) => return refused(&ctx, None, &r),
    };
    let Some(id) = v["session"].as_str().map(str::to_string) else {
        return Reply::Json(Response::error(
            500,
            "host_failed",
            "the host gave no session",
        ));
    };
    // Granted at once, before the session comes up, so the phone's event
    // streams follow it from its first event.
    if !(ctx.grant)(&id) {
        return Reply::Json(Response::error(
            404,
            "not_found",
            "this device isn't paired any more",
        ));
    }
    let folder = v["directory"].as_str().unwrap_or(&directory).to_string();
    (ctx.audit)("session_started", Some(&id), Some(&folder));
    let Some(mut session) = held(&ctx, &id).await else {
        return Reply::Json(start_timeout());
    };
    if let Some(body) = first {
        let sent = super::routes::send_message(ctx.clone(), &id, &body).await;
        if let Reply::Json(r) = &sent {
            if r.status >= 300 {
                // Started, but the message didn't go: say both.
                session["first_message_error"] = r.body["error"].clone();
            }
        }
    }
    Reply::Json(Response {
        status: 201,
        body: session,
    })
}

/// `POST /v1/sessions/{id}/open`: reopen a closed session this device has.
pub async fn open(ctx: Arc<Ctx>, id: &str) -> Reply {
    if let Some(v) = listed(&ctx, id) {
        return Reply::Json(Response::ok(v));
    }
    let by = ctx.device_name.clone();
    if let Err(r) = ask(
        &ctx,
        Req::Open {
            session: id.to_string(),
            by,
        },
    )
    .await
    {
        return refused(&ctx, Some(id), &r);
    }
    (ctx.audit)("session_reopened", Some(id), None);
    match held(&ctx, id).await {
        Some(v) => Reply::Json(Response::ok(v)),
        None => Reply::Json(start_timeout()),
    }
}

/// `POST /v1/sessions/{id}/stop`: stop a background session this device
/// has.
pub async fn stop(ctx: Arc<Ctx>, id: &str) -> Reply {
    match ask(
        &ctx,
        Req::Stop {
            session: id.to_string(),
        },
    )
    .await
    {
        Ok(_) => {
            (ctx.audit)("session_stopped", Some(id), None);
            Reply::Json(Response::ok(json!({"id": id, "stopped": true})))
        }
        Err(r) => refused(&ctx, Some(id), &r),
    }
}

#[cfg(test)]
#[path = "hosting_tests.rs"]
mod tests;
