//! Photos without text, light loading and early refusals (D61) end to
//! end, in process: the gateway on loopback iroh with relays off, the
//! scripted owner of [`super::control_tests`], fake device keys and a
//! session store on disk. Waits are on responses, events and conditions
//! with deadlines, never fixed sleeps.

use super::control_tests::{code, post, until, Owner};
use super::http::{Response, MAX_BODY, MAX_UPLOAD};
use super::phone::{self, Raw};
use super::photo::tests::{jpeg, png};
use super::photo_tests::eventually;
use super::uploads::Limits;
use super::watch_tests::{get, instant, subscribe, W, WAIT};
use codesmith_ai::{Media, Message, Part, Role};
use serde_json::{json, Value};

async fn upload(c: &iroh::endpoint::Connection, session: &str, bytes: &[u8]) -> String {
    let r = tokio::time::timeout(
        WAIT,
        phone::request(
            c,
            "POST",
            &format!("/v1/sessions/{session}/attachments?name=p.png"),
            &[],
            bytes,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(r.status, 200, "{}", r.body);
    r.body["id"].as_str().unwrap().to_string()
}

async fn fetch(c: &iroh::endpoint::Connection, path: &str) -> Raw {
    tokio::time::timeout(WAIT, phone::fetch(c, path))
        .await
        .unwrap()
        .unwrap()
}

fn files(w: &W) -> usize {
    let d = w.db.parent().unwrap().join(super::uploads::DIR);
    std::fs::read_dir(d).map(|r| r.count()).unwrap_or(0)
}

fn user(parts: Vec<Part>) -> Message {
    Message {
        role: Role::User,
        parts,
    }
}

fn image(mime: &str, bytes: &[u8], name: &str) -> Media {
    Media::base64(mime, crate::media::base64(bytes)).named(name)
}

fn tool_result(media: Vec<Media>) -> Part {
    Part::ToolResult {
        id: "c1".into(),
        name: "read".into(),
        content: "read it".into(),
        is_error: false,
        media,
    }
}

/// The message whose record seq is `seq` in a snapshot or page.
fn at(body: &Value, seq: i64) -> &Value {
    let i = body["seqs"]
        .as_array()
        .unwrap()
        .iter()
        .position(|s| s.as_i64() == Some(seq))
        .unwrap_or_else(|| panic!("no message at {seq}: {body}"));
    &body["messages"][i]
}

/// A phone may send photos without text: the owner gets `""`, the stream's
/// `user_message` has `"text": ""` and the photos, and nothing is made up.
/// Without photos, text is still required; a bad `text` is still 400 and
/// leaves the photos to send again.
#[tokio::test(flavor = "multi_thread")]
async fn photos_go_without_text() {
    let w = W::start(instant()).await;
    w.stored("ses_a");
    let tap = w.tap("ses_a").await;
    let (owner, mut turns) = Owner::new(&[&tap]);
    w.hub.set_controller(owner.clone());
    let (_p, c) = w.phone(&["ses_a"]).await;
    let mut e = subscribe(&c, "ses_a").await;
    for (i, body) in [
        json!({}),
        json!({"text": ""}),
        json!({"text": null}),
        json!({"text": "  \n\t"}),
        json!({"text": "", "attachments": []}),
        json!({"attachments": null}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = post(&c, "/v1/sessions/ses_a/messages", body.clone()).await;
        assert_eq!(code(&r), (400, Some("bad_request")), "{i}: {body}");
    }
    for (round, text) in [None, Some(""), Some("   \n")].into_iter().enumerate() {
        let id = upload(&c, "ses_a", &png(4, 3)).await;
        // A text that isn't a string is still refused, and the photo stays.
        let r = post(
            &c,
            "/v1/sessions/ses_a/messages",
            json!({"text": 7, "attachments": [{"id": id}]}),
        )
        .await;
        assert_eq!(code(&r), (400, Some("bad_request")));
        assert_eq!(files(&w), 1, "round {round}: kept after the 400");
        let mut body = json!({"attachments": [{"id": id}], "client_id": format!("c{round}")});
        if let Some(t) = text {
            body["text"] = json!(t);
        }
        let r = post(&c, "/v1/sessions/ses_a/messages", body).await;
        assert_eq!(r.status, 202, "round {round}: {}", r.body);
        let (_, sent, _) = turns.recv().await.unwrap();
        assert_eq!(sent, "", "round {round}: no text made up");
        assert_eq!(owner.photos.lock().unwrap().last().unwrap().len(), 1);
        let m = until(&mut e, "user_message").await;
        assert_eq!(m["text"], "", "round {round}");
        assert_eq!(m["attachments"][0]["id"], id.as_str());
        assert_eq!(m["client_id"], format!("c{round}"));
        assert_eq!(files(&w), 0, "used up");
        owner.finish("ses_a");
        until(&mut e, "session_status").await;
    }
    assert!(turns.try_recv().is_err());
    let log = w.store().log(None, 100).unwrap();
    let sent: Vec<_> = log.iter().filter(|a| a.action == "prompt_sent").collect();
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().all(|a| a.detail.as_deref() == Some("photos=1")));
    w.stop().await;
}

/// The stored history `light_session` writes: a pasted image (in the blob
/// store), a reply, a tool's image, an image stored inline (before the
/// blob store), and one the provider fetches from a URL. Their seqs.
struct Stored {
    pasted: i64,
    reply: i64,
    tool: i64,
    inline: i64,
    remote: i64,
}

fn light_session(w: &W, id: &str) -> Stored {
    w.stored(id);
    let pasted = w.append(
        id,
        user(vec![
            Part::text("look at this"),
            Part::Media(image("image/png", &png(7, 5), "shot.png")),
        ]),
    );
    let reply = w.append(
        id,
        Message {
            role: Role::Assistant,
            parts: vec![Part::text("I see it.")],
        },
    );
    let tool = w.append(
        id,
        user(vec![tool_result(vec![image(
            "image/png",
            &png(3, 2),
            "a.png",
        )])]),
    );
    let st = w.sessions();
    st.set_media_blob(false);
    let inline = st
        .append(
            id,
            &crate::store::Record::Message {
                message: user(vec![Part::Media(image(
                    "image/jpeg",
                    &jpeg(9, 4),
                    "old.jpg",
                ))]),
            },
        )
        .unwrap();
    let remote = w.append(
        id,
        user(vec![Part::Media(Media::url(
            "image/png",
            "https://example.invalid/x.png",
        ))]),
    );
    Stored {
        pasted,
        reply,
        tool,
        inline,
        remote,
    }
}

/// `?media=meta` describes every media item without its data, and each
/// `ref` fetches exactly the bytes the full snapshot carries, with its
/// type. Without the option nothing changes.
#[tokio::test(flavor = "multi_thread")]
async fn meta_describes_media_and_a_ref_fetches_it() {
    let w = W::start(instant()).await;
    let s = light_session(&w, "ses_m");
    let (_p, c) = w.phone(&["ses_m"]).await;
    let full = get(&c, "/v1/sessions/ses_m").await;
    assert_eq!(full.status, 200, "{}", full.body);
    assert!(
        at(&full.body, s.pasted)["parts"][1]["data"]["source"]["base64"].is_string(),
        "unchanged without the option"
    );
    for path in [
        "/v1/sessions/ses_m?media=meta",
        "/v1/sessions/ses_m/messages?media=meta",
        "/v1/sessions/ses_m/messages?limit=10&media=meta",
    ] {
        let r = get(&c, path).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        let b = &r.body;
        let text = b.to_string();
        assert!(!text.contains("base64"), "{path}: no data: {text}");
        let p = at(b, s.pasted);
        assert_eq!(p["text"], "look at this");
        assert_eq!(p["parts"][0]["type"], "text");
        assert_eq!(p["parts"][1]["type"], "media");
        assert_eq!(
            p["parts"][1]["data"],
            json!({"type": "image/png", "name": "shot.png", "bytes": png(7, 5).len(),
                   "width": 7, "height": 5, "ref": format!("{}/1", s.pasted)})
        );
        assert_eq!(at(b, s.reply)["parts"][0]["data"], json!("I see it."));
        let t = &at(b, s.tool)["parts"][0]["data"];
        assert_eq!(t["content"], "read it");
        assert_eq!(
            t["media"],
            json!([{"type": "image/png", "name": "a.png", "bytes": png(3, 2).len(),
                    "width": 3, "height": 2, "ref": format!("{}/0/0", s.tool)}])
        );
        let i = &at(b, s.inline);
        assert_eq!(i["text"], "", "photos-only: an empty text, nothing made up");
        assert_eq!(
            i["parts"][0]["data"],
            json!({"type": "image/jpeg", "name": "old.jpg", "bytes": jpeg(9, 4).len(),
                   "width": 9, "height": 4, "ref": format!("{}/0", s.inline)})
        );
        assert_eq!(
            at(b, s.remote)["parts"][0]["data"],
            json!({"type": "image/png", "url": "https://example.invalid/x.png"}),
            "fetched by the provider: no ref"
        );
    }
    for (r, want, t) in [
        (format!("{}/1", s.pasted), png(7, 5), "image/png"),
        (format!("{}/0/0", s.tool), png(3, 2), "image/png"),
        (format!("{}/0", s.inline), jpeg(9, 4), "image/jpeg"),
    ] {
        let got = fetch(&c, &format!("/v1/sessions/ses_m/media/{r}")).await;
        assert_eq!(got.status, 200, "{r}");
        assert_eq!(got.body, want, "{r}: the bytes");
        assert_eq!(got.header("content-type"), Some(t));
        assert_eq!(got.header("content-length"), Some(&*want.len().to_string()));
        assert_eq!(got.header("x-content-type-options"), Some("nosniff"));
    }
    // An unknown value is refused, not ignored.
    let r = get(&c, "/v1/sessions/ses_m?media=full").await;
    assert_eq!(code(&r), (400, Some("bad_request")));
    let r = get(&c, "/v1/sessions/ses_m/messages?media=").await;
    assert_eq!(code(&r), (400, Some("bad_request")));
    w.stop().await;
}

/// A held session's snapshot is described the same way, and its refs
/// fetch while a process holds it.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_sessions_media_is_described_and_fetched() {
    let w = W::start(instant()).await;
    let s = light_session(&w, "ses_h");
    let _tap = w.tap("ses_h").await;
    let (_p, c) = w.phone(&["ses_h"]).await;
    let r = get(&c, "/v1/sessions/ses_h?media=meta").await;
    assert_eq!(r.body["owner"], "tui");
    let d = &at(&r.body, s.pasted)["parts"][1]["data"];
    assert_eq!(d["ref"], format!("{}/1", s.pasted));
    let got = fetch(
        &c,
        &format!("/v1/sessions/ses_h/media/{}", d["ref"].as_str().unwrap()),
    )
    .await;
    assert_eq!((got.status, got.body), (200, png(7, 5)));
    w.stop().await;
}

/// Only a device with a grant on the session reads its media; a reference
/// is the session's own, and one that names nothing, or a part that isn't
/// media, is 404; so is one an undo hid, or one whose blob is gone. A
/// stored type can't put anything in the response's head.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_granted_device_fetches_and_bad_refs_are_404() {
    let w = W::start(instant()).await;
    let s = light_session(&w, "ses_m");
    // Another session, its image at a seq that's text in ses_m.
    w.stored("ses_n");
    let secret = png(11, 11);
    let n_seq = w.append(
        "ses_n",
        user(vec![Part::Media(image("image/png", &secret, "s.png"))]),
    );
    let (_p, c) = w.phone(&["ses_m"]).await;
    let (_q, other) = w.phone(&["ses_n"]).await;
    let (_r, none) = w.phone(&[]).await;
    let good = format!("/v1/sessions/ses_m/media/{}/1", s.pasted);
    assert_eq!(fetch(&c, &good).await.status, 200);
    for (conn, what) in [(&other, "a grant on another session"), (&none, "no grant")] {
        let r = fetch(conn, &good).await;
        assert_eq!(r.status, 404, "{what}");
        assert!(!r.body.windows(4).any(|w| w == b"\x89PNG"), "{what}");
        assert_eq!(get(conn, "/v1/sessions/ses_m?media=meta").await.status, 404);
    }
    // ses_n's seq, asked of ses_m: never ses_n's image.
    let r = fetch(&c, &format!("/v1/sessions/ses_m/media/{n_seq}/0")).await;
    assert_ne!(r.body, secret);
    assert_eq!(r.status, 404, "seq {n_seq} of ses_m is text");
    let r = fetch(&c, &format!("/v1/sessions/ses_n/media/{n_seq}/0")).await;
    assert_eq!(r.status, 404, "no grant on ses_n");
    let bad = [
        format!("{}/0", s.pasted),   // a text part
        format!("{}/2", s.pasted),   // past the parts
        format!("{}/1/0", s.pasted), // media isn't a tool's result
        format!("{}/0", s.reply),    // the assistant's text
        format!("{}/0", s.tool),     // a tool's result needs its item
        format!("{}/0/1", s.tool),   // past its items
        format!("{}/0", s.remote),   // the provider fetches it
        format!("{}/1", s.pasted + 1000),
        "0/0".into(),
        "999999999999999/0".into(),
        format!("0{}/1", s.pasted), // one spelling only
        format!("{}/01", s.pasted),
        format!("-{}/1", s.pasted),
        format!("{}", s.pasted),
        format!("{}/1/0/0", s.pasted),
        "x/y".into(),
        "".into(),
        format!("{}/%31", s.pasted),
    ];
    for r in &bad {
        let got = fetch(&c, &format!("/v1/sessions/ses_m/media/{r}")).await;
        assert_eq!(got.status, 404, "{r:?}");
        let v: Value = serde_json::from_slice(&got.body).unwrap();
        assert_eq!(v["error"]["code"], "not_found", "{r:?}");
    }
    // A blob that's gone: described as the note a full snapshot has, and
    // not fetched.
    let conn = rusqlite::Connection::open(w.db.parent().unwrap().join("codesmith.db")).unwrap();
    conn.execute(
        "DELETE FROM blob WHERE hash = ?1",
        [crate::blob::hash(&png(3, 2))],
    )
    .unwrap();
    let meta = get(&c, "/v1/sessions/ses_m?media=meta").await.body;
    let full = get(&c, "/v1/sessions/ses_m").await.body;
    assert_eq!(
        at(&meta, s.tool),
        at(&full, s.tool),
        "the same note, part for part"
    );
    let got = fetch(&c, &format!("/v1/sessions/ses_m/media/{}/0/0", s.tool)).await;
    assert_eq!(got.status, 404);
    // An undo hides it: no longer listed, nor fetched.
    w.sessions()
        .append(
            "ses_m",
            &crate::store::Record::Revert {
                from_seq: s.inline,
                after: "t".into(),
            },
        )
        .unwrap();
    let meta = get(&c, "/v1/sessions/ses_m?media=meta").await.body;
    assert!(!meta["seqs"].as_array().unwrap().contains(&json!(s.inline)));
    let got = fetch(&c, &format!("/v1/sessions/ses_m/media/{}/0", s.inline)).await;
    assert_eq!(got.status, 404, "hidden by the undo");
    // A stored type that would add a header is sent as octet-stream.
    w.stored("ses_t");
    let odd = w.append(
        "ses_t",
        user(vec![Part::Media(image(
            "image/png\r\nx-evil: 1",
            &png(2, 2),
            "x.png",
        ))]),
    );
    let (_t, tc) = w.phone(&["ses_t"]).await;
    let got = fetch(&tc, &format!("/v1/sessions/ses_t/media/{odd}/0")).await;
    assert_eq!(got.status, 200);
    assert_eq!(got.header("content-type"), Some("application/octet-stream"));
    assert!(got.header("x-evil").is_none());
    assert_eq!(got.body, png(2, 2));
    w.stop().await;
}

/// A big item streams whole, many at once; a device that stops reading
/// part way gives its place back; the machine sends at most
/// [`super::light::AT_ONCE`] at once and the rest wait their turn; one
/// over the most the machine sends is 413. The waits are on the places'
/// counts and on progress, not on how long a fetch takes from when it
/// was asked: a fetch's time in the queue isn't charged to it.
#[tokio::test(flavor = "multi_thread")]
async fn big_items_stream_and_are_bounded() {
    use super::light::AT_ONCE;
    use rand::{RngCore, SeedableRng};
    let w = W::start(instant()).await;
    let places = w.ready.places.clone();
    w.stored("ses_b");
    let mut rng = rand::rngs::StdRng::seed_from_u64(7);
    let mut big = vec![0u8; 12 * 1024 * 1024];
    rng.fill_bytes(&mut big);
    let seq = w.append(
        "ses_b",
        user(vec![Part::Media(image("image/png", &big, "big.png"))]),
    );
    // Bigger than a stream's receive window, so a send of it can't end
    // before the device reads.
    let mut mid = vec![0u8; 2 * 1024 * 1024];
    rng.fill_bytes(&mut mid);
    let mseq = w.append(
        "ses_b",
        user(vec![Part::Media(image("image/png", &mid, "mid.png"))]),
    );
    let (_p, c) = w.phone(&["ses_b"]).await;
    let meta = get(&c, "/v1/sessions/ses_b?media=meta").await.body;
    assert_eq!(
        at(&meta, seq)["parts"][0]["data"],
        json!({"type": "image/png", "name": "big.png", "bytes": big.len(), "ref": format!("{seq}/0")}),
        "no dimensions when the head isn't an image's"
    );
    assert!(meta.to_string().len() < 4096, "light");
    let path = format!("/v1/sessions/ses_b/media/{seq}/0");
    // A device reading the first bytes of the big item, then nothing more.
    let reader = || async {
        let (mut send, mut recv) = c.open_bi().await.unwrap();
        send.write_all(&super::http::request_bytes("GET", &path, &[], b""))
            .await
            .unwrap();
        send.finish().unwrap();
        let mut buf = [0u8; 1024];
        let got = tokio::time::timeout(WAIT, recv.read(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert!(got.is_some_and(|n| n > 0), "the answer began");
        (send, recv)
    };
    // Readers that stop part way: their places come back.
    for _ in 0..(AT_ONCE * 3) {
        let (_send, mut recv) = reader().await;
        recv.stop(0u32.into()).unwrap();
    }
    eventually("the stopped readers' places come back", || {
        places.taken() == 0
    })
    .await;
    // Devices that read nothing more hold every place for as long as the
    // bytes are on their way; a fetch beyond them waits for a place, and
    // gets the whole item once one is given back.
    let mut held = vec![];
    for _ in 0..AT_ONCE {
        held.push(reader().await);
    }
    assert_eq!(places.taken(), AT_ONCE, "a place for each send under way");
    let fifth = {
        let (c, path) = (c.clone(), path.clone());
        tokio::spawn(async move { phone::fetch(&c, &path).await.unwrap() })
    };
    eventually("the fifth fetch waits or takes a place", || {
        places.waiting() == 1 || places.taken() > AT_ONCE
    })
    .await;
    assert_eq!(
        (places.taken(), places.waiting()),
        (AT_ONCE, 1),
        "no more than {AT_ONCE} at once"
    );
    held.pop().unwrap().1.stop(0u32.into()).unwrap();
    let r = tokio::time::timeout(WAIT, fifth).await.unwrap().unwrap();
    assert_eq!(r.status, 200);
    assert!(r.body == big, "whole");
    for (_send, mut recv) in held {
        recv.stop(0u32.into()).unwrap();
    }
    eventually("every place is given back", || places.taken() == 0).await;
    // Many at once: ten ask together and none reads until AT_ONCE sends
    // are under way and the rest wait, however slow the machine. Then all
    // read, and each gets the whole item. A fetch can wait behind the
    // others for a place, so the deadline is on progress: one finishes
    // within WAIT of the last.
    let mpath = format!("/v1/sessions/ses_b/media/{mseq}/0");
    let mut asked = vec![];
    for _ in 0..10 {
        let (mut send, recv) = c.open_bi().await.unwrap();
        send.write_all(&super::http::request_bytes("GET", &mpath, &[], b""))
            .await
            .unwrap();
        send.finish().unwrap();
        asked.push((send, recv));
    }
    eventually("AT_ONCE sends under way and the rest waiting", || {
        (places.taken(), places.waiting()) == (AT_ONCE, 10 - AT_ONCE)
    })
    .await;
    let mut tasks = tokio::task::JoinSet::new();
    for (send, recv) in asked {
        tasks.spawn(async move {
            let _send = send;
            phone::answer(recv).await.unwrap()
        });
    }
    while let Some(r) = tokio::time::timeout(WAIT, tasks.join_next())
        .await
        .expect("a fetch finished in time")
    {
        let r = r.unwrap();
        assert_eq!(r.status, 200);
        assert!(r.body == mid, "whole");
    }
    eventually("every place is given back", || places.taken() == 0).await;
    // Over the most one fetch sends (kept inline: too big for a blob).
    let st = w.sessions();
    st.set_media_blob(false);
    let huge = vec![1u8; super::light::MAX_FETCH + 1];
    let hseq = st
        .append(
            "ses_b",
            &crate::store::Record::Message {
                message: user(vec![Part::Media(image("image/png", &huge, "huge.png"))]),
            },
        )
        .unwrap();
    let r = fetch(&c, &format!("/v1/sessions/ses_b/media/{hseq}/0")).await;
    assert_eq!(r.status, 413);
    w.stop().await;
}

/// Question 4 (D61): a request refused from its head (413 over the size,
/// 429 over the quota) is answered while the device is still writing its
/// body; then its request stream is stopped (STOP_SENDING, code 0), so
/// the write fails, and the answer's side is never reset: the device
/// reads the whole answer. Rounds, for timing.
#[tokio::test(flavor = "multi_thread")]
async fn an_early_refusal_is_answered_then_the_body_stopped() {
    let w = W::start_with(instant(), |o| {
        o.upload_limits = Limits {
            per_device: 1,
            ..Default::default()
        }
    })
    .await;
    w.stored("ses_a");
    let _tap = w.tap("ses_a").await;
    let (_p, c) = w.phone(&["ses_a"]).await;
    // One waiting fills this device's quota: the next upload is 429.
    upload(&c, "ses_a", &png(2, 2)).await;
    let cases = [
        (
            "/v1/sessions/ses_a/attachments",
            MAX_UPLOAD + 1,
            413,
            "too_large",
        ),
        (
            "/v1/sessions/ses_a/messages",
            MAX_BODY + 1,
            413,
            "too_large",
        ),
        (
            "/v1/sessions/ses_a/attachments",
            1024 * 1024,
            429,
            "too_many_uploads",
        ),
    ];
    for round in 0..8 {
        for (path, len, status, want) in cases {
            for concurrent in [true, false] {
                let (mut send, mut recv) = c.open_bi().await.unwrap();
                let head = format!("POST {path} HTTP/1.1\r\ncontent-length: {len}\r\n\r\n");
                send.write_all(head.as_bytes()).await.unwrap();
                // Keep writing, past the Content-Length if need be, until
                // the machine stops the stream.
                let writer = async move {
                    let chunk = vec![0x55u8; 64 * 1024];
                    let mut sent = 0usize;
                    loop {
                        if let Err(e) = send.write_all(&chunk).await {
                            return (e, sent);
                        }
                        sent += chunk.len();
                        assert!(sent < 256 << 20, "never stopped");
                    }
                };
                let (answer, (err, sent)) = if concurrent {
                    let w = tokio::spawn(writer);
                    let a = tokio::time::timeout(WAIT, recv.read_to_end(1 << 20)).await;
                    let e = tokio::time::timeout(WAIT, w).await.unwrap().unwrap();
                    (a, e)
                } else {
                    // A client that writes before it reads.
                    let e = tokio::time::timeout(WAIT, writer).await.unwrap();
                    let a = tokio::time::timeout(WAIT, recv.read_to_end(1 << 20)).await;
                    (a, e)
                };
                let bytes = answer
                    .unwrap()
                    .unwrap_or_else(|e| panic!("round {round} {path}: the answer was cut: {e}"));
                let r: Response = super::http::parse_response(&bytes).unwrap();
                assert_eq!(
                    code(&r),
                    (status, Some(want)),
                    "round {round} {path} {concurrent}"
                );
                match err {
                    iroh::endpoint::WriteError::Stopped(c) => {
                        assert_eq!(c.into_inner(), u64::from(super::gateway::STOP_UNREAD))
                    }
                    e => panic!("round {round} {path}: {e:?}"),
                }
                assert!(sent < len + (8 << 20), "{path}: stopped soon ({sent})");
            }
        }
    }
    // The connection is fine afterwards.
    assert_eq!(get(&c, "/v1/machine").await.status, 200);
    w.stop().await;
}

/// G4: the light shapes and the feature are what the schema says.
#[tokio::test(flavor = "multi_thread")]
async fn light_loading_matches_the_published_schema() {
    let schema: Value =
        serde_json::from_str(include_str!("../../../../docs/remote-protocol.schema.json")).unwrap();
    let defs = &schema["$defs"];
    let w = W::start(instant()).await;
    let s = light_session(&w, "ses_m");
    let (_p, c) = w.phone(&["ses_m"]).await;
    let m = get(&c, "/v1/machine").await.body;
    assert!(m["features"]
        .as_array()
        .unwrap()
        .contains(&json!("media_meta")));
    let props: std::collections::BTreeSet<&str> = defs["mediaMeta"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let b = get(&c, "/v1/sessions/ses_m?media=meta").await.body;
    for d in [
        &at(&b, s.pasted)["parts"][1]["data"],
        &at(&b, s.tool)["parts"][0]["data"]["media"][0],
        &at(&b, s.remote)["parts"][0]["data"],
    ] {
        for k in d.as_object().unwrap().keys() {
            assert!(props.contains(k.as_str()), "{k} in the schema");
        }
        for k in defs["mediaMeta"]["required"].as_array().unwrap() {
            assert!(d.get(k.as_str().unwrap()).is_some(), "{k} in {d}");
        }
    }
    let pattern = defs["mediaMeta"]["properties"]["ref"]["pattern"]
        .as_str()
        .unwrap();
    assert_eq!(
        pattern,
        "^(0|[1-9][0-9]{0,14})/(0|[1-9][0-9]{0,14})(/(0|[1-9][0-9]{0,14}))?$"
    );
    assert!(defs["messageRequest"]["required"]
        .as_array()
        .is_none_or(|r| !r.contains(&json!("text"))));
    w.stop().await;
}
