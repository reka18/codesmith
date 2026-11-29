//! Photos from a phone (D51) end to end, in process: the gateway on
//! loopback iroh with relays off, an owner's hub with the scripted owner
//! of [`super::control_tests`], and fake device keys. Waits are on
//! responses, events and conditions with deadlines, never fixed sleeps.

use super::control::{self, Frame, Request};
use super::control_tests::{code, post, send, until, Owner};
use super::http::{Response, MAX_UPLOAD};
use super::phone;
use super::photo::tests::{jpeg, png};
use super::store::Scope;
use super::tap::Refusal;
use super::uploads::Limits;
use super::watch_tests::{instant, subscribe, W, WAIT};
use serde_json::{json, Value};
use std::time::Duration;

/// Upload `bytes` as a photo to `session`, named `name`.
async fn upload(
    c: &iroh::endpoint::Connection,
    session: &str,
    name: &str,
    bytes: &[u8],
) -> Response {
    let path = if name.is_empty() {
        format!("/v1/sessions/{session}/attachments")
    } else {
        format!("/v1/sessions/{session}/attachments?name={name}")
    };
    tokio::time::timeout(WAIT, phone::request(c, "POST", &path, &[], bytes))
        .await
        .unwrap()
        .unwrap()
}

fn files(w: &W) -> usize {
    let d = w.db.parent().unwrap().join(super::uploads::DIR);
    std::fs::read_dir(d).map(|r| r.count()).unwrap_or(0)
}

/// Wait until `f` holds, up to [`WAIT`].
async fn eventually(what: &str, f: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !f() {
        assert!(tokio::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A JPEG with an EXIF segment holding a GPS position and a comment.
fn tagged_jpeg() -> Vec<u8> {
    let plain = jpeg(64, 48);
    let body = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\0\0\0\0\0GPSLatitude 37.7749 N".to_vec();
    let mut out = plain[..2].to_vec();
    out.extend_from_slice(&[0xff, 0xe1]);
    out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&body);
    out.extend_from_slice(&plain[2..]);
    out
}

/// A POST's head alone, saying its body is `len` bytes, and the answer.
async fn head_only(c: &iroh::endpoint::Connection, path: &str, len: usize) -> Response {
    let (mut s, mut rx) = c.open_bi().await.unwrap();
    let head = format!("POST {path} HTTP/1.1\r\ncontent-length: {len}\r\n\r\n");
    s.write_all(head.as_bytes()).await.unwrap();
    let bytes = tokio::time::timeout(WAIT, rx.read_to_end(1 << 20))
        .await
        .unwrap()
        .unwrap();
    super::http::parse_response(&bytes).unwrap()
}

fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// The whole path: a phone uploads a photo with its location in it and
/// sends it with a message; the owner gets the cleaned photo, the stream's
/// `user_message` lists it without its data, the audit log says so
/// without content, and the upload is used up.
#[tokio::test(flavor = "multi_thread")]
async fn a_photo_is_uploaded_cleaned_and_sent_once() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    let tap = w.tap("ses_a").await;
    let (owner, mut turns) = Owner::new(&[&tap]);
    w.hub.set_controller(owner.clone());
    let (_p, c) = w.phone(&[("ses_a", Scope::Control)]).await;
    let mut e = subscribe(&c, "ses_a").await;
    let r = upload(&c, "ses_a", "IMG%200042.jpg", &tagged_jpeg()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let id = r.body["id"].as_str().unwrap().to_string();
    assert!(id.starts_with("att_"));
    assert_eq!(r.body["type"], "image/jpeg");
    assert_eq!(r.body["name"], "IMG 0042.jpg", "percent-decoded");
    assert_eq!(
        (r.body["width"].clone(), r.body["height"].clone()),
        (json!(64), json!(48))
    );
    assert_eq!(r.body["expires_in"], 3600);
    assert_eq!(
        r.body["bytes"].as_u64().unwrap() as usize,
        jpeg(64, 48).len()
    );
    assert_eq!(files(&w), 1);
    let r = post(
        &c,
        "/v1/sessions/ses_a/messages",
        json!({"text": "what is this?", "attachments": [{"id": id}], "client_id": "c1"}),
    )
    .await;
    assert_eq!(r.status, 202, "{}", r.body);
    turns.recv().await.unwrap();
    let got = owner.photos.lock().unwrap().pop().unwrap();
    assert_eq!(got.len(), 1);
    let bytes = crate::media::unbase64(&got[0].data).unwrap();
    assert!(
        !has(&bytes, b"GPSLatitude") && !has(&bytes, b"Exif"),
        "cleaned"
    );
    assert_eq!(bytes, jpeg(64, 48));
    assert_eq!(got[0].name, "IMG 0042.jpg");
    let m = until(&mut e, "user_message").await;
    assert_eq!(m["text"], "what is this?");
    assert_eq!(
        m["attachments"],
        json!([{"id": id, "type": "image/jpeg", "bytes": bytes.len(), "name": "IMG 0042.jpg", "width": 64, "height": 48}]),
        "metadata only"
    );
    // Used up: gone from disk, and its id is 404 now.
    assert_eq!(files(&w), 0);
    owner.finish("ses_a");
    until(&mut e, "session_status").await;
    let r = post(
        &c,
        "/v1/sessions/ses_a/messages",
        json!({"text": "again", "attachments": [{"id": id}]}),
    )
    .await;
    assert_eq!(code(&r), (404, Some("not_found")));
    let log = w.store().log(None, 100).unwrap();
    let up = log.iter().find(|a| a.action == "photo_uploaded").unwrap();
    assert_eq!(up.detail.as_deref(), Some("image/jpeg"));
    let sent = log.iter().find(|a| a.action == "prompt_sent").unwrap();
    assert_eq!(sent.detail.as_deref(), Some("photos=1"));
    assert!(!format!("{log:?}").contains("what is this"), "no content");
    w.stop().await;
}

/// A watch grant may not upload or delete (403); no grant is 404; a
/// session no process holds is 409; another device's upload, or one from
/// another session, is 404 to a message and to a delete.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_device_and_session_it_came_from_may_use_it() {
    let w = W::start(instant()).await;
    for s in ["ses_a", "ses_b", "ses_w", "ses_closed"] {
        w.stored(s);
    }
    let a = w.tap("ses_a").await;
    let b = w.tap("ses_b").await;
    let wt = w.tap("ses_w").await;
    let (owner, mut turns) = Owner::new(&[&a, &b, &wt]);
    w.hub.set_controller(owner);
    let (_p, c) = w
        .phone(&[
            ("ses_a", Scope::Control),
            ("ses_b", Scope::Control),
            ("ses_w", Scope::Watch),
            ("ses_closed", Scope::Control),
        ])
        .await;
    let (_q, other) = w.phone(&[("ses_a", Scope::Control)]).await;
    let img = jpeg(8, 8);
    assert_eq!(
        code(&upload(&c, "ses_w", "", &img).await),
        (403, Some("forbidden_scope"))
    );
    let r = send(
        &c,
        "DELETE",
        &format!("/v1/sessions/ses_w/attachments/att_{}", "0".repeat(32)),
        &Value::Null,
    )
    .await;
    assert_eq!(code(&r), (403, Some("forbidden_scope")));
    assert_eq!(
        code(&upload(&c, "ses_nope", "", &img).await),
        (404, Some("not_found"))
    );
    assert_eq!(
        code(&upload(&c, "ses_closed", "", &img).await),
        (409, Some("closed"))
    );
    let mine = upload(&c, "ses_a", "", &img).await.body["id"]
        .as_str()
        .unwrap()
        .to_string();
    let theirs = upload(&other, "ses_a", "", &img).await.body["id"]
        .as_str()
        .unwrap()
        .to_string();
    for (conn, session, id, what) in [
        (&c, "ses_a", &theirs, "another device's"),
        (&c, "ses_b", &mine, "another session's"),
        (&other, "ses_a", &mine, "another device's, the other way"),
    ] {
        let r = post(
            conn,
            &format!("/v1/sessions/{session}/messages"),
            json!({"text": "x", "attachments": [{"id": id}]}),
        )
        .await;
        assert_eq!(code(&r), (404, Some("not_found")), "{what}");
        let r = send(
            conn,
            "DELETE",
            &format!("/v1/sessions/{session}/attachments/{id}"),
            &Value::Null,
        )
        .await;
        assert_eq!(code(&r), (404, Some("not_found")), "delete {what}");
    }
    assert!(turns.try_recv().is_err(), "nothing reached the owner");
    assert_eq!(files(&w), 2, "both still there");
    // Each may delete its own.
    let r = send(
        &c,
        "DELETE",
        &format!("/v1/sessions/ses_a/attachments/{mine}"),
        &Value::Null,
    )
    .await;
    assert_eq!((r.status, r.body["deleted"].clone()), (200, json!(true)));
    assert_eq!(files(&w), 1);
    w.stop().await;
}

/// What isn't a JPEG or PNG is 415, whatever its Content-Type says; a
/// truncated or garbled one is 415; a decompression bomb is 413 from its
/// header; a polyglot is kept without what was stuck on; over 5 MiB is
/// 413 before its body is read. Nothing refused is kept.
#[tokio::test(flavor = "multi_thread")]
async fn bad_files_are_refused_and_nothing_is_kept() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    let tap = w.tap("ses_a").await;
    let (owner, _turns) = Owner::new(&[&tap]);
    w.hub.set_controller(owner);
    let (_p, c) = w.phone(&[("ses_a", Scope::Control)]).await;
    let full = jpeg(64, 64);
    let mut bomb = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bomb.extend_from_slice(&100_000u32.to_be_bytes());
    bomb.extend_from_slice(&100_000u32.to_be_bytes());
    bomb.extend_from_slice(&[8, 2, 0, 0, 0]);
    let crc = {
        let mut c = 0xffff_ffffu32;
        for &x in &bomb[12..] {
            c ^= x as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    (c >> 1) ^ 0xedb8_8320
                } else {
                    c >> 1
                };
            }
        }
        !c
    };
    bomb.extend_from_slice(&crc.to_be_bytes());
    bomb.extend_from_slice(b"\0\0\0\0IEND\xae\x42\x60\x82");
    for (b, want, what) in [
        (b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec(), 415, "heic"),
        (b"\0\0\0\x18ftypisom\0\0\0\0isomiso2".to_vec(), 415, "video"),
        (b"GIF89a\x01\0\x01\0\0\0\0;".to_vec(), 415, "gif"),
        (
            b"<html><script>x()</script></html>".to_vec(),
            415,
            "garbage",
        ),
        (vec![], 415, "empty"),
        (full[..full.len() / 2].to_vec(), 415, "a truncated jpeg"),
        (bomb, 413, "a decompression bomb"),
    ] {
        let r = upload(&c, "ses_a", "", &b).await;
        let codes = if want == 415 {
            "unsupported_type"
        } else {
            "too_large"
        };
        assert_eq!(code(&r), (want, Some(codes)), "{what}: {}", r.body);
    }
    // A JPEG with a zip and a script stuck on after it: kept, without them.
    let mut poly = full.clone();
    poly.extend_from_slice(b"PK\x03\x04<script>evil()</script>");
    let r = upload(&c, "ses_a", "", &poly).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["bytes"].as_u64().unwrap() as usize, full.len());
    assert_eq!(files(&w), 1);
    let kept = std::fs::read(
        w.db.parent()
            .unwrap()
            .join(super::uploads::DIR)
            .join(r.body["id"].as_str().unwrap()),
    )
    .unwrap();
    assert!(!has(&kept, b"<script>"));
    // 5 MiB + 1 is refused from its Content-Length, before the body: the
    // answer comes though nothing of the body is sent.
    let r = head_only(&c, "/v1/sessions/ses_a/attachments", MAX_UPLOAD + 1).await;
    assert_eq!(code(&r), (413, Some("too_large")));
    // Exactly 5 MiB is taken (padding after the end is dropped).
    let mut at_limit = jpeg(16, 16);
    at_limit.resize(MAX_UPLOAD, 0);
    let r = upload(&c, "ses_a", "", &at_limit).await;
    assert_eq!(r.status, 200, "{}", r.body);
    // Other routes keep the 64 KiB limit.
    let r = head_only(&c, "/v1/sessions/ses_a/messages", 64 * 1024 + 1).await;
    assert_eq!(code(&r), (413, Some("too_large")));
    assert_eq!(files(&w), 2);
    w.stop().await;
}

/// Four photos in one message is 400; three go, in order; a message the
/// owner refuses (busy, or a command that takes none) leaves its photos
/// to send again.
#[tokio::test(flavor = "multi_thread")]
async fn three_photos_at_most_and_a_refused_message_keeps_them() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    let tap = w.tap("ses_a").await;
    let (owner, mut turns) = Owner::new(&[&tap]);
    w.hub.set_controller(owner.clone());
    let (_p, c) = w.phone(&[("ses_a", Scope::Control)]).await;
    let mut ids = Vec::new();
    for (i, b) in [jpeg(10, 10), png(11, 11), jpeg(12, 12), png(13, 13)]
        .iter()
        .enumerate()
    {
        let r = upload(&c, "ses_a", &format!("p{i}"), b).await;
        assert_eq!(r.status, 200);
        ids.push(json!({"id": r.body["id"]}));
    }
    let r = post(
        &c,
        "/v1/sessions/ses_a/messages",
        json!({"text": "x", "attachments": ids}),
    )
    .await;
    assert_eq!(code(&r), (400, Some("bad_request")));
    assert!(turns.try_recv().is_err());
    *owner.refuse.lock().unwrap() = Some(Refusal::bad("/compact takes no photos"));
    let three = json!({"text": "x", "attachments": ids[..3]});
    let r = post(&c, "/v1/sessions/ses_a/messages", three.clone()).await;
    assert_eq!(code(&r), (400, Some("bad_request")));
    *owner.refuse.lock().unwrap() = Some(Refusal::busy());
    let r = post(&c, "/v1/sessions/ses_a/messages", three.clone()).await;
    assert_eq!(code(&r), (409, Some("busy")));
    assert_eq!(files(&w), 4, "kept after each refusal");
    let r = post(&c, "/v1/sessions/ses_a/messages", three).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let got = owner.photos.lock().unwrap().pop().unwrap();
    let names: Vec<&str> = got.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["p0", "p1", "p2"], "in the order given");
    assert_eq!(got[1].mime, "image/png");
    assert_eq!(files(&w), 1, "the three were used");
    w.stop().await;
}

/// An id reused after it expired is 404, and the sweep deletes the file.
#[tokio::test(flavor = "multi_thread")]
async fn an_expired_upload_is_gone() {
    let ttl = Duration::from_millis(300);
    let w = W::start_with(instant(), |o| {
        o.upload_limits = Limits {
            ttl,
            ..Default::default()
        }
    })
    .await;
    w.stored("ses_a");
    let tap = w.tap("ses_a").await;
    let (owner, mut turns) = Owner::new(&[&tap]);
    w.hub.set_controller(owner);
    let (_p, c) = w.phone(&[("ses_a", Scope::Control)]).await;
    let r = upload(&c, "ses_a", "", &jpeg(8, 8)).await;
    assert_eq!(r.body["expires_in"], 0, "whole seconds");
    let id = r.body["id"].as_str().unwrap().to_string();
    let at = std::time::Instant::now();
    // The sweep runs each second; wait until it has deleted it.
    eventually("the expired upload is swept", || files(&w) == 0).await;
    assert!(at.elapsed() >= ttl);
    let r = post(
        &c,
        "/v1/sessions/ses_a/messages",
        json!({"text": "x", "attachments": [{"id": id}]}),
    )
    .await;
    assert_eq!(code(&r), (404, Some("not_found")));
    assert!(turns.try_recv().is_err());
    w.stop().await;
}

/// Revoking the device, or the session's process letting it go, deletes
/// its uploads.
#[tokio::test(flavor = "multi_thread")]
async fn revoking_or_closing_the_session_deletes_them() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    w.stored("ses_b");
    let a = w.tap("ses_a").await;
    let _b = w.tap("ses_b").await;
    let (_p, c) = w
        .phone(&[("ses_a", Scope::Control), ("ses_b", Scope::Control)])
        .await;
    let (q, qc) = w.phone(&[("ses_a", Scope::Control)]).await;
    assert_eq!(upload(&c, "ses_a", "", &jpeg(8, 8)).await.status, 200);
    assert_eq!(upload(&c, "ses_b", "", &jpeg(8, 8)).await.status, 200);
    assert_eq!(upload(&qc, "ses_a", "", &jpeg(8, 8)).await.status, 200);
    assert_eq!(files(&w), 3);
    match control::call(&w.dir, Request::Revoke { device: q.id() })
        .await
        .unwrap()
    {
        Frame::Ok => {}
        f => panic!("{f:?}"),
    }
    assert_eq!(files(&w), 2, "the revoked device's went");
    a.release();
    assert!(w.hub.sync().await);
    eventually("ses_a's upload goes with it", || files(&w) == 1).await;
    w.stop().await;
}

/// A photo with a message that's still with the owner can't go with
/// another (409), nor be deleted meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn a_photo_goes_with_one_message_at_a_time() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    let tap = w.tap("ses_a").await;
    let (owner, _turns) = Owner::new(&[&tap]);
    w.hub.set_controller(owner.clone());
    let (_p, c) = w.phone(&[("ses_a", Scope::Control)]).await;
    let id = upload(&c, "ses_a", "", &jpeg(8, 8)).await.body["id"].clone();
    let (go, gate) = tokio::sync::oneshot::channel();
    *owner.gate.lock().unwrap() = Some(gate);
    let body = json!({"text": "x", "attachments": [{"id": id}]});
    let first = {
        let (c, body) = (c.clone(), body.clone());
        tokio::spawn(async move { post(&c, "/v1/sessions/ses_a/messages", body).await })
    };
    eventually("the first is with the owner", || {
        owner.gate.lock().unwrap().is_none()
    })
    .await;
    let r = post(&c, "/v1/sessions/ses_a/messages", body.clone()).await;
    assert_eq!(code(&r), (409, Some("busy")), "{}", r.body);
    let r = send(
        &c,
        "DELETE",
        &format!("/v1/sessions/ses_a/attachments/{}", id.as_str().unwrap()),
        &Value::Null,
    )
    .await;
    assert_eq!(r.status, 404);
    let _ = go.send(());
    // The gated command was refused (500): the photo waits again.
    assert_eq!(first.await.unwrap().status, 500);
    let r = post(&c, "/v1/sessions/ses_a/messages", body).await;
    assert_eq!(r.status, 202, "{}", r.body);
    w.stop().await;
}

/// Stress: many uploads at once from one phone keep to its limits (three
/// arriving, ten waiting); each kept one has its own id and file, and
/// every answer is 200 or 429.
#[tokio::test(flavor = "multi_thread")]
async fn concurrent_uploads_keep_to_the_limits() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    let _tap = w.tap("ses_a").await;
    let (_p, c) = w.phone(&[("ses_a", Scope::Control)]).await;
    let img = jpeg(200, 200);
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..24 {
        let (c, img) = (c.clone(), img.clone());
        tasks.spawn(async move { upload(&c, "ses_a", "", &img).await });
    }
    let mut ids = std::collections::HashSet::new();
    while let Some(r) = tasks.join_next().await {
        let r = r.unwrap();
        match r.status {
            200 => assert!(ids.insert(r.body["id"].as_str().unwrap().to_string())),
            429 => assert_eq!(r.body["error"]["code"], "too_many_uploads"),
            s => panic!("{s}: {}", r.body),
        }
    }
    assert!(!ids.is_empty() && ids.len() <= 10, "{}", ids.len());
    assert_eq!(files(&w), ids.len());
    // Waiting ones count: past ten, more are refused until some go.
    while files(&w) < 10 {
        let r = upload(&c, "ses_a", "", &img).await;
        assert_eq!(r.status, 200);
    }
    assert_eq!(
        code(&upload(&c, "ses_a", "", &img).await),
        (429, Some("too_many_uploads"))
    );
    w.stop().await;
}

/// G4: the upload's answer and the feature are what the schema says.
#[tokio::test(flavor = "multi_thread")]
async fn the_upload_matches_the_published_schema() {
    let schema: Value =
        serde_json::from_str(include_str!("../../../../docs/remote-protocol.schema.json")).unwrap();
    let defs = &schema["$defs"];
    let w = W::start(instant()).await;
    w.stored("ses_a");
    let _tap = w.tap("ses_a").await;
    let (_p, c) = w.phone(&[("ses_a", Scope::Control)]).await;
    let r = upload(&c, "ses_a", "", &png(3, 3)).await;
    for k in defs["upload"]["required"].as_array().unwrap() {
        assert!(
            r.body.get(k.as_str().unwrap()).is_some(),
            "{k} in {}",
            r.body
        );
    }
    let props: Vec<&String> = defs["attachment"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    let mut want: Vec<String> = r
        .body
        .as_object()
        .unwrap()
        .keys()
        .filter(|k| *k != "expires_in")
        .cloned()
        .collect();
    want.sort();
    let mut props: Vec<String> = props.into_iter().cloned().collect();
    props.sort();
    assert_eq!(props, want);
    assert!(defs["messageRequest"]["properties"]["attachments"].is_object());
    w.stop().await;
}
