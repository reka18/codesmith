use super::*;
use crate::remote::low::Filter;
use crate::remote::mirror::{Info, Limits, Mirror, Origin, Out};
use rand::{Rng, SeedableRng};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Words for made-up text: common English and what code is made of.
/// Nothing here is from a session.
const WORDS: &[&str] = &[
    "the",
    "a",
    "to",
    "of",
    "and",
    "in",
    "is",
    "it",
    "that",
    "for",
    "this",
    "with",
    "on",
    "I",
    "will",
    "now",
    "file",
    "function",
    "test",
    "tests",
    "error",
    "change",
    "update",
    "add",
    "remove",
    "fix",
    "read",
    "run",
    "check",
    "Let",
    "me",
    "look",
    "at",
    "The",
    "found",
    "Done",
    "should",
    "need",
    "can",
    "not",
    "line",
    "returns",
    "value",
    "type",
    "after",
    "before",
    "first",
    "next",
    "then",
    "so",
    "but",
    "fn",
    "let",
    "mut",
    "pub",
    "use",
    "impl",
    "struct",
    "return",
    "const",
    "if",
    "else",
    "match",
    "for",
    "async",
    "await",
    "import",
    "export",
    "from",
    "def",
    "class",
    "self",
    "None",
    "true",
    "false",
    "null",
    "src/",
    "crates/",
    "tests/",
    ".rs",
    ".ts",
    ".md",
    ".json",
    "main",
    "lib",
    "mod",
    "README",
    "Cargo.toml",
    "()",
    "{",
    "}",
    "=>",
    "->",
    "::",
    "==",
    "!=",
    "&&",
    "//",
    "\"",
    "`",
    "```",
    ".",
    ",",
    ":",
    ";",
    "\n",
    "\n\n",
    "ok",
    "passed",
    "failed",
    "warning:",
    "error:",
    "Compiling",
    "Finished",
    "Running",
    "$",
    "0",
    "1",
    "2",
];

fn hex(rng: &mut impl Rng, n: usize) -> String {
    (0..n)
        .map(|_| char::from(b"0123456789abcdef"[rng.gen_range(0..16)]))
        .collect()
}

fn pick<T: Copy>(rng: &mut impl Rng, of: &[T]) -> T {
    of[rng.gen_range(0..of.len())]
}

fn words(rng: &mut impl Rng, n: usize) -> String {
    let mut s = String::new();
    for _ in 0..n {
        let w = WORDS[rng.gen_range(0..WORDS.len())];
        s.push_str(w);
        if !w.ends_with('\n') && rng.gen_range(0..5) != 0 {
            s.push(' ');
        }
    }
    s
}

fn path(rng: &mut impl Rng) -> String {
    let dirs = [
        "src",
        "crates/core/src",
        "tests",
        "docs",
        "lib",
        "app",
        "cmd",
    ];
    let ext = ["rs", "ts", "md", "json", "py", "go", "toml"];
    format!(
        "{}/{}.{}",
        dirs[rng.gen_range(0..dirs.len())],
        WORDS[rng.gen_range(0..40)].to_lowercase(),
        ext[rng.gen_range(0..ext.len())]
    )
}

/// One made-up event body, in the shapes the protocol has.
fn made_up(rng: &mut impl Rng) -> Value {
    let call = format!("toolu_{}", hex(rng, 20));
    let child = format!("ses_{}", hex(rng, 17));
    let tools = [
        "shell", "read", "write", "edit", "grep", "glob", "list", "webfetch", "todo", "subagent",
        "patch",
    ];
    let name = tools[rng.gen_range(0..tools.len())];
    let n = rng.gen_range(1..40);
    match rng.gen_range(0..40) {
        0..=9 => json!({"type": "text", "delta": words(rng, n)}),
        10..=12 => json!({"type": "reasoning", "delta": words(rng, n)}),
        13 => json!({"type": "child_text", "session": child, "delta": words(rng, n)}),
        14 => json!({"type": "child_reasoning", "session": child, "delta": words(rng, n)}),
        15..=17 => {
            let input = match name {
                "shell" => json!({"command": words(rng, 4), "description": words(rng, 5)}),
                "read" | "list" => json!({"path": path(rng)}),
                "write" => json!({"path": path(rng), "content": words(rng, n * 4)}),
                "edit" => json!({"path": path(rng), "old": words(rng, n), "new": words(rng, n)}),
                "grep" | "glob" => json!({"pattern": words(rng, 2), "path": path(rng)}),
                "webfetch" => json!({"url": format!("https://example.com/{}", hex(rng, 6))}),
                _ => json!({"description": words(rng, 6), "prompt": words(rng, n)}),
            };
            let mut v = json!({"type": "tool_start", "id": call, "name": name, "input": input});
            if rng.gen_range(0..6) == 0 {
                v["session"] = json!(child);
            }
            v
        }
        18..=20 => json!({"type": "tool_output", "id": call, "delta": words(rng, n)}),
        21 => {
            json!({"type": "tool_progress", "id": call, "metadata": {"lines": n, "bytes": n * 40}})
        }
        22..=25 => {
            let lines = pick(rng, &[1, 3, 12, 60, 300]);
            let out: String = (0..lines).map(|_| format!("{}\n", words(rng, 6))).collect();
            json!({"type": "tool_end", "id": call, "name": name, "output": out, "error": rng.gen_range(0..8) == 0})
        }
        26 => {
            json!({"type": "permission", "id": format!("perm_{}", hex(rng, 12)), "action": pick(rng, &["edit", "shell", "write", "webfetch"]),
                     "resources": [path(rng)], "title": words(rng, 4), "save": [words(rng, 2)],
                     "diff": format!("--- a/{0}\n+++ b/{0}\n@@ -1,3 +1,3 @@\n-{1}\n+{2}\n", path(rng), words(rng, 6), words(rng, 6))})
        }
        27 => json!({"type": "question", "id": format!("q_{}", hex(rng, 12)),
                     "prompts": [{"question": words(rng, 8), "header": words(rng, 2), "options": [{"label": words(rng, 2), "description": words(rng, 6)}], "multiple": false}]}),
        28 => {
            json!({"type": "prompt_resolved", "id": format!("perm_{}", hex(rng, 12)), "kind": pick(rng, &["permission", "question"]),
                     "reply": pick(rng, &["once", "session", "always", "reject"]),
                     "by": {"kind": pick(rng, &["terminal", "device", "timeout"]), "name": "Phone"}})
        }
        29 => json!({"type": "notice", "message": words(rng, 8)}),
        30 => {
            json!({"type": "retry", "attempt": rng.gen_range(1..4), "error": words(rng, 6), "wait_ms": rng.gen_range(500..30000)})
        }
        31 => {
            json!({"type": "todos", "todos": [{"content": words(rng, 5), "status": pick(rng, &["pending", "in_progress", "completed"])},
                                                 {"content": words(rng, 5), "status": "pending"}]})
        }
        32 => {
            json!({"type": "step_end", "reason": pick(rng, &["stop", "tool_calls", "length"]), "finish": {"normalized": "stop", "raw": "end_turn"},
                     "usage": {"input": rng.gen_range(100..90000), "output": rng.gen_range(1..4000), "cache_read": rng.gen_range(0..80000), "cache_write": 0}})
        }
        33 => {
            json!({"type": "child_start", "session": child, "parent": format!("ses_{}", hex(rng, 17)), "depth": 1, "title": words(rng, 4), "agent": "general", "tool": call})
        }
        34 => {
            json!({"type": "child_end", "session": child, "status": pick(rng, &["done", "failed", "interrupted"]), "error": null})
        }
        35 => {
            json!({"type": "media", "mime": "image/png", "name": "image.png", "size": rng.gen_range(1000..900000)})
        }
        36 => {
            json!({"type": "compacted", "before": rng.gen_range(50000..200000), "after": rng.gen_range(1000..20000)})
        }
        37 => json!({"type": "queued", "count": 1, "next": words(rng, 5)}),
        38 => {
            json!({"type": "user_message", "text": words(rng, n), "attachments": [], "client_id": hex(rng, 12)})
        }
        _ => json!({"type": "user_message", "text": words(rng, 6),
                    "attachments": [{"id": format!("att_{}", hex(rng, 16)), "type": "image/jpeg", "bytes": rng.gen_range(10000..4000000), "name": "IMG_0042.jpg", "width": 4032, "height": 3024}]}),
    }
}

/// Made-up events as they go over the wire: numbered and enveloped by the
/// real [`Mirror`] (so keys are in the order real events have them), half
/// of them through a low stream's [`Filter`]. The same for a seed, always.
pub(in crate::remote) fn samples(seed: u64, sessions: usize) -> Vec<String> {
    let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
    let mut out = vec![];
    for i in 0..sessions {
        let m = Mirror::new(
            &format!("ses_{}", hex(&mut rng, 17)),
            &hex(&mut rng, 16),
            Info {
                agent: ["build", "plan"][i % 2].into(),
                model: "anthropic/claude-sonnet-4-5".into(),
                directory: "/home/user/project".into(),
                ..Default::default()
            },
            0,
            Limits {
                merge_window: Duration::ZERO,
                ..Default::default()
            },
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        m.connect(Some(Arc::new(move |_: &str, o: Out| {
            if let Out::Event(e) = o {
                s.lock().unwrap().push(e)
            }
        })));
        // Seqs and turns as a long-lived session has them.
        for _ in 0..rng.gen_range(0..4) {
            m.config(
                pick(&mut rng, &["build", "plan"]),
                "openai/gpt-5",
                Some("high"),
            );
            m.config("build", "anthropic/claude-sonnet-4-5", None);
        }
        let origin = match rng.gen_range(0..3) {
            0 => Origin::terminal(),
            1 => Origin::device("Phone"),
            _ => Origin::resumed(),
        };
        m.turn_start(&origin, Some(&words(&mut rng, 8)));
        for _ in 0..rng.gen_range(5..60) {
            m.push(made_up(&mut rng));
        }
        match rng.gen_range(0..4) {
            0 => m.done(Some("aborted"), json!({}), 9, None),
            _ => m.done(
                None,
                json!({"usage": {"input": rng.gen_range(100..90000), "output": rng.gen_range(1..4000), "cache_read": 0, "cache_write": 0},
                       "title": words(&mut rng, 4)}),
                rng.gen_range(1..400),
                None,
            ),
        }
        m.idle();
        let events = seen.lock().unwrap().clone();
        if i % 2 == 0 {
            out.extend(events.iter().map(Value::to_string));
        } else {
            let mut f = Filter::default();
            let mut now = Instant::now();
            let mut low = vec![];
            for e in events {
                now += Duration::from_millis(pick(&mut rng, &[0, 0, 50, 200, 700]));
                low.extend(f.due(now));
                low.extend(f.push(e, now));
            }
            low.extend(f.flush());
            out.extend(low.iter().map(Value::to_string));
        }
    }
    out
}

/// How many bytes `events` are as frames with `dictionary`, beside their
/// JSON alone.
fn packed(events: &[String], dictionary: &[u8]) -> (usize, usize) {
    let d = EncoderDictionary::copy(dictionary, LEVEL);
    let mut z = Compressor::with_prepared_dictionary(&d).unwrap();
    let mut total = (0, 0);
    for e in events {
        let c = z.compress(e.as_bytes()).unwrap();
        total.0 += 4 + c.len().min(e.len());
        total.1 += e.len();
    }
    total
}

/// Not a test: makes a new dictionary. A new dictionary is a new media
/// type (`-2`), for both ends, so this is run on purpose:
/// `TELCHAR_TRAIN_DICTIONARY=<size> cargo test -p telchar-core --lib
/// train_the_dictionary -- --ignored --nocapture`. It prints what each
/// size would save on events it wasn't trained on, and writes the one
/// asked for.
#[test]
#[ignore]
fn train_the_dictionary() {
    let train = samples(1, 1500);
    let held_out = samples(2, 300);
    let bytes: usize = train.iter().map(String::len).sum();
    println!(
        "{} training events, {bytes} bytes; {} held out",
        train.len(),
        held_out.len()
    );
    let (none, raw) = packed(&held_out, &[]);
    println!("no dictionary: {none} of {raw} ({}%)", none * 100 / raw);
    for size in [2, 4, 8, 16, 32, 64] {
        let d = zstd::dict::from_samples(&train, size * 1024).unwrap();
        let (with, _) = packed(&held_out, &d);
        println!(
            "{size} KiB ({} bytes): {with} of {raw} ({}%)",
            d.len(),
            with * 100 / raw
        );
    }
    if let Some(size) = std::env::var("TELCHAR_TRAIN_DICTIONARY")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
    {
        let d = zstd::dict::from_samples(&train, size * 1024).unwrap();
        let to = concat!(env!("CARGO_MANIFEST_DIR"), "/src/remote/events-1.dict");
        std::fs::write(to, &d).unwrap();
        println!("wrote {to}: {} bytes", d.len());
    }
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

fn dictionary_id() -> u32 {
    u32::from_le_bytes(DICTIONARY[4..8].try_into().unwrap())
}

fn request(headers: &[(&str, &str)]) -> Request {
    Request {
        method: "GET".into(),
        path: "/v1/events".into(),
        query: String::new(),
        headers: headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        body: vec![],
    }
}

fn decode_one(frame: &[u8]) -> Result<Frame, FrameError> {
    let (f, used) = Decoder::new().unwrap().read(frame)?.expect("a whole frame");
    assert_eq!(used, frame.len());
    Ok(f)
}

const FIXTURE: &str = include_str!("testdata/remote_frames.json");

/// The dictionary is the one the protocol's document names, by its hash:
/// a different one is a different media type, for both ends.
#[test]
fn the_dictionary_is_the_published_one() {
    assert_eq!(sha256(DICTIONARY), DICTIONARY_SHA256);
    assert_eq!(DICTIONARY.len(), 8192);
    assert_eq!(
        &DICTIONARY[..4],
        &[0x37, 0xa4, 0x30, 0xec],
        "a zstd dictionary"
    );
    let id = dictionary_id();
    assert!(
        (32_768..1 << 31).contains(&id),
        "{id}: in the range for private dictionaries"
    );
    let doc = include_str!("../../../../docs/remote-protocol.md");
    assert!(
        doc.contains(DICTIONARY_SHA256),
        "the protocol names its hash"
    );
    assert!(doc.contains(MEDIA_TYPE));
    assert!(doc.contains(&id.to_string()), "and its id");
    let f: Value = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(f["media_type"], MEDIA_TYPE);
    assert_eq!(
        f["dictionary"],
        json!({"file": "events-1.dict", "bytes": 8192, "sha256": DICTIONARY_SHA256, "id": id})
    );
}

#[test]
fn a_frame_is_flags_a_length_and_one_event() {
    let mut e = Encoder::new().unwrap();
    let json = r#"{"delta":"Looking at it now.","epoch":"9c0e5f7a1b2c3d4e","seq":42,"session":"ses_1a2b3c4d5e6f7a8b9","ts":1764300000042,"turn":"trn_9c0e5f7a1b2c3d4e_7","type":"text","v":1}"#;
    let f = e.event(json.as_bytes(), true).unwrap();
    assert_eq!(f[0], COMPRESSED);
    let len = u32::from_be_bytes([0, f[1], f[2], f[3]]) as usize;
    assert_eq!(len, f.len() - 4);
    assert!(
        f.len() < json.len() * 2 / 3,
        "{} of {}",
        f.len(),
        json.len()
    );
    assert_eq!(&f[4..8], &[0x28, 0xb5, 0x2f, 0xfd], "a zstd frame");
    assert_eq!(
        zstd::zstd_safe::get_frame_content_size(&f[4..])
            .ok()
            .flatten(),
        Some(json.len() as u64)
    );
    assert_eq!(
        zstd::zstd_safe::get_dict_id_from_frame(&f[4..]).map(u32::from),
        Some(dictionary_id())
    );
    assert_eq!(
        decode_one(&f),
        Ok(Frame::Event {
            id: true,
            json: json.as_bytes().to_vec()
        })
    );
    // Without an id: bit 1, the same payload.
    let n = e.event(json.as_bytes(), false).unwrap();
    assert_eq!((n[0], &n[1..]), (COMPRESSED | NO_ID, &f[1..]));
    assert_eq!(
        decode_one(&n),
        Ok(Frame::Event {
            id: false,
            json: json.as_bytes().to_vec()
        })
    );
    // What compression doesn't shrink goes as it is.
    let odd = r#"{"k":"q7#Zp!x9"}"#;
    let p = e.event(odd.as_bytes(), true).unwrap();
    assert_eq!((p[0], &p[4..]), (0, odd.as_bytes()));
    assert_eq!(
        decode_one(&p),
        Ok(Frame::Event {
            id: true,
            json: odd.as_bytes().to_vec()
        })
    );
    // A ping, and what no frame carries.
    assert_eq!(decode_one(&PING), Ok(Frame::Ping));
    assert_eq!(e.event(b"", true), None);
    assert_eq!(e.event(&vec![b' '; MAX_EVENT + 1], true), None);
    assert!(e.event(&vec![b' '; MAX_EVENT], true).is_some());
    // From the owners' SSE frames, with and without an id.
    let ev: Value = serde_json::from_str(json).unwrap();
    let sse = crate::remote::owners::event_frame(&ev);
    assert_eq!(sse_event(&sse), Some((true, ev.to_string().as_str())));
    assert_eq!(e.sse(&sse), e.event(ev.to_string().as_bytes(), true));
    let reset = crate::remote::owners::reset_frame("ses_a", "gap");
    let f = e.sse(&reset).unwrap();
    assert_eq!(f[0] & NO_ID, NO_ID);
    match decode_one(&f).unwrap() {
        Frame::Event { id: false, json } => {
            assert_eq!(
                serde_json::from_slice::<Value>(&json).unwrap()["reason"],
                "gap"
            )
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(e.sse(": ping\n\n"), None);
}

/// D64, the rule itself: an event's bytes depend on that event and the
/// fixed dictionary, never on what the stream carried before it. So what
/// an attacker planted earlier can't change the size of what follows.
#[test]
fn each_event_is_compressed_alone() {
    let secret = "AKIAIOSFODNN7EXAMPLE/wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
    let event =
        json!({"v": 1, "epoch": "9c0e5f7a1b2c3d4e", "seq": 500, "session": "ses_1a2b3c4d5e6f7a8b9",
                       "turn": "trn_9c0e5f7a1b2c3d4e_7", "ts": 1764300000500u64, "type": "tool_end",
                       "id": "toolu_0123456789abcdefabcd", "name": "shell",
                       "output": format!("AWS_SECRET={secret}\n"), "error": false})
        .to_string();
    let alone = Encoder::new()
        .unwrap()
        .event(event.as_bytes(), true)
        .unwrap();
    // After thousands of other events, some holding the same secret, some
    // a guess at it: byte for byte the same.
    let mut e = Encoder::new().unwrap();
    for (i, s) in samples(7, 40).iter().enumerate() {
        e.event(s.as_bytes(), true).unwrap();
        if i % 50 == 0 {
            let guess = json!({"type": "tool_end", "output": format!("AWS_SECRET={}", &secret[..i % secret.len()])}).to_string();
            e.event(guess.as_bytes(), true).unwrap();
            e.event(event.as_bytes(), false).unwrap();
        }
    }
    assert_eq!(e.event(event.as_bytes(), true).unwrap(), alone);
    // And a guess planted in an earlier event doesn't make it any smaller,
    // as it would in one stream compressed whole.
    let whole = |guess: &str| {
        let planted = json!({"type": "text", "delta": format!("AWS_SECRET={guess}")}).to_string();
        zstd::bulk::compress(format!("{planted}\n{event}").as_bytes(), LEVEL)
            .unwrap()
            .len()
    };
    assert!(
        whole(secret) < whole("ZZZZZZZZZZZZZZZZZZZZ/zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"),
        "what the rule prevents"
    );
}

/// What a client refuses, and that nothing it's given makes it read or
/// allocate past an event's limit.
#[test]
fn a_client_refuses_frames_it_must_not_take() {
    let mut d = Decoder::new().unwrap();
    // Not all here yet.
    for partial in [
        &b""[..],
        &[1],
        &[1, 0, 0],
        &[1, 0, 0, 9],
        &[0, 0, 0, 2, b'{'],
    ] {
        assert_eq!(d.read(partial), Ok(None), "{partial:?}");
    }
    // Reserved bits, on an event and on an empty frame.
    for flags in [4u8, 8, 0x80, 0xff, 5] {
        assert_eq!(
            d.read(&[flags, 0, 0, 1, b'x']),
            Err(FrameError::Flags(flags))
        );
    }
    assert_eq!(
        d.read(&[COMPRESSED, 0, 0, 0]),
        Err(FrameError::Flags(COMPRESSED))
    );
    assert_eq!(d.read(&[NO_ID, 0, 0, 0]), Err(FrameError::Flags(NO_ID)));
    // A length past an event's limit: refused from the head, whatever follows.
    assert_eq!(d.read(&[0, 0x10, 0, 1]), Err(FrameError::TooLarge));
    assert_eq!(d.read(&[1, 0xff, 0xff, 0xff]), Err(FrameError::TooLarge));
    assert_eq!(
        d.read(&[0, 0x10, 0, 0]),
        Ok(None),
        "exactly the limit waits for its bytes"
    );
    // A small frame that says it decodes to more than the limit (a bomb):
    // refused by its header, nothing decoded.
    let frame = |payload: &[u8]| {
        let mut f = vec![COMPRESSED];
        f.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..]);
        f.extend_from_slice(payload);
        f
    };
    let dict = EncoderDictionary::copy(DICTIONARY, LEVEL);
    let mut z = Compressor::with_prepared_dictionary(&dict).unwrap();
    let bomb = z.compress(&vec![b'a'; MAX_EVENT + 1]).unwrap();
    assert!(bomb.len() < 1000);
    assert_eq!(d.read(&frame(&bomb)), Err(FrameError::TooLarge));
    let fits = z.compress(&vec![b'a'; MAX_EVENT]).unwrap();
    assert!(matches!(
        d.read(&frame(&fits)),
        Ok(Some((Frame::Event { .. }, _)))
    ));
    // Not a zstd frame, a cut one, one with no size in its header, one
    // for another dictionary.
    assert_eq!(
        d.read(&frame(b"{\"type\":\"text\"}")),
        Err(FrameError::Corrupt)
    );
    let good = z
        .compress(br#"{"type":"notice","message":"hello hello hello hello"}"#)
        .unwrap();
    assert_eq!(
        d.read(&frame(&good[..good.len() - 3])),
        Err(FrameError::Corrupt)
    );
    let mut flipped = good.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 0x55;
    assert!(matches!(
        d.read(&frame(&flipped)),
        Err(FrameError::Corrupt) | Ok(Some(_))
    ));
    let mut unsized_ = Compressor::new(LEVEL).unwrap();
    unsized_
        .set_parameter(CParameter::ContentSizeFlag(false))
        .unwrap();
    let no_size = unsized_.compress(b"{}").unwrap();
    assert_eq!(d.read(&frame(&no_size)), Err(FrameError::Corrupt));
    let other = EncoderDictionary::copy(
        &zstd::dict::from_samples(&samples(9, 60), 2048).unwrap(),
        LEVEL,
    );
    let theirs = Compressor::with_prepared_dictionary(&other)
        .unwrap()
        .compress(samples(9, 1)[0].as_bytes())
        .unwrap();
    assert_eq!(d.read(&frame(&theirs)), Err(FrameError::Corrupt));
    // It still reads a good frame after refusing bad ones.
    assert!(matches!(
        d.read(&frame(&good)),
        Ok(Some((Frame::Event { id: true, .. }, _)))
    ));
}

/// Bounded property tests. Every made-up event, and odd JSON, comes back
/// byte for byte, however the stream's bytes are cut into reads; and no
/// bytes at all make the reader panic or take more than a frame's limit.
#[test]
fn frames_round_trip_and_garbage_is_refused() {
    let mut rng = rand::rngs::StdRng::seed_from_u64(65);
    let mut events = samples(3, 30);
    for _ in 0..200 {
        let n = rng.gen_range(0..300);
        let text: String = (0..n)
            .map(|_| ['a', 'é', '🦀', '"', '\\', '\n', '\u{0}', ' '][rng.gen_range(0..8)])
            .collect();
        events.push(json!({"type": "text", "delta": text, "seq": rng.gen::<u32>()}).to_string());
    }
    events.push("{}".into());
    events.push(json!({"type": "tool_end", "output": hex(&mut rng, 200_000)}).to_string());
    let mut e = Encoder::new().unwrap();
    let mut wire = vec![];
    let mut ids = vec![];
    for (i, ev) in events.iter().enumerate() {
        let id = i % 5 != 0;
        ids.push(id);
        wire.extend(e.event(ev.as_bytes(), id).unwrap());
        if i % 17 == 0 {
            wire.extend(PING);
        }
    }
    for round in 0..6 {
        let mut d = Decoder::new().unwrap();
        let (mut buf, mut at, mut got) = (Vec::new(), 0, Vec::new());
        while at < wire.len() || !buf.is_empty() {
            let n = match round {
                0 => wire.len(),
                1 => 1,
                _ => rng.gen_range(1..5000),
            }
            .min(wire.len() - at);
            buf.extend_from_slice(&wire[at..at + n]);
            at += n;
            while let Some((f, used)) = d.read(&buf).unwrap() {
                buf.drain(..used);
                if let Frame::Event { id, json } = f {
                    got.push((id, String::from_utf8(json).unwrap()));
                }
            }
            assert!(
                at < wire.len() || buf.is_empty(),
                "round {round}: bytes left over"
            );
        }
        let want: Vec<(bool, String)> = ids.iter().copied().zip(events.iter().cloned()).collect();
        assert_eq!(got, want, "round {round}");
    }
    // Garbage, and good frames with bytes changed.
    let mut d = Decoder::new().unwrap();
    for _ in 0..3000 {
        let n = rng.gen_range(0..64);
        let mut junk: Vec<u8> = (0..n).map(|_| rng.gen()).collect();
        if rng.gen_range(0..2) == 0 && junk.len() > 4 {
            // A plausible head: known flags and a short length.
            junk[0] &= 3;
            junk[1] = 0;
            junk[2] = 0;
        }
        match d.read(&junk) {
            Ok(Some((Frame::Event { json, .. }, used))) => {
                assert!(json.len() <= MAX_EVENT && used <= junk.len())
            }
            Ok(Some((Frame::Ping, 4))) | Ok(None) | Err(_) => {}
            other => panic!("{other:?}"),
        }
    }
    let good = e.event(events[0].as_bytes(), true).unwrap();
    for i in 0..good.len() {
        for bit in [1u8, 0x10, 0x80] {
            let mut bad = good.clone();
            bad[i] ^= bit;
            if let Ok(Some((Frame::Event { json, .. }, _))) = d.read(&bad) {
                assert!(json.len() <= MAX_EVENT);
            }
        }
    }
}

#[test]
fn accept_asks_for_frames_and_accept_encoding_for_a_coding() {
    for yes in [
        MEDIA_TYPE.to_string(),
        format!("text/event-stream, {MEDIA_TYPE}"),
        format!(" {} ; q=0.5 ", MEDIA_TYPE.to_uppercase()),
        format!("{MEDIA_TYPE};q=1, */*;q=0.1"),
    ] {
        assert!(wants_frames(&request(&[("accept", &yes)])), "{yes}");
    }
    for no in [
        "".to_string(),
        "*/*".to_string(),
        "text/event-stream".to_string(),
        // The old name is refused (D79), and so are other versions.
        crate::remote::old_wire::media_type(),
        "application/x-telchar-events-2".to_string(),
        "application/x-telchar-events".to_string(),
        format!("{MEDIA_TYPE}x"),
        format!("{MEDIA_TYPE};q=0"),
        format!("{MEDIA_TYPE};q=0.0"),
        format!("{MEDIA_TYPE};q=nope"),
        format!("{MEDIA_TYPE};q=7"),
    ] {
        assert!(!wants_frames(&request(&[("accept", &no)])), "{no}");
    }
    assert!(!wants_frames(&request(&[])));
    assert!(!wants_frames(&request(&[("accept-encoding", MEDIA_TYPE)])));
    let take = |h: &str| accepted(&request(&[("accept-encoding", h)]));
    use Encoding::*;
    for (h, want) in [
        ("zstd", Some(Zstd)),
        ("gzip", Some(Gzip)),
        ("x-gzip", Some(Gzip)),
        ("zstd, gzip", Some(Zstd)),
        ("gzip, zstd", Some(Zstd)),
        ("GZIP , ZSTD", Some(Zstd)),
        ("gzip;q=1.0, zstd;q=0.5", Some(Gzip)),
        ("gzip;q=0.5, zstd;q=0.5", Some(Zstd)),
        ("zstd;q=0, gzip", Some(Gzip)),
        ("zstd;q=0, gzip;q=0", None),
        ("br, deflate, identity", None),
        ("identity", None),
        ("", None),
        ("*", Some(Zstd)),
        ("*;q=0", None),
        ("*;q=0.2, gzip;q=0.9", Some(Gzip)),
        ("zstd;q=0, *", Some(Gzip)),
        ("zstd;q=bad, gzip;q=2", None),
        ("br;q=1, zstd ; q = 0.3", Some(Zstd)),
    ] {
        assert_eq!(take(h), want, "{h}");
    }
    assert_eq!(accepted(&request(&[])), None);
    assert_eq!(accepted(&request(&[("accept", "zstd")])), None);
}

#[test]
fn an_answer_is_coded_when_asked_large_enough_and_smaller() {
    let page = serde_json::to_vec(&json!({"output": "cc -c file.c -o file.o\n".repeat(3000), "offset": 0,
                                           "next": 65536, "more": true, "running": false, "error": false}))
    .unwrap();
    for (h, name) in [("zstd", "zstd"), ("gzip", "gzip"), ("gzip, zstd", "zstd")] {
        let e = body(&request(&[("accept-encoding", h)]), &page).unwrap();
        assert_eq!((e.status, e.encoding.name()), (200, name));
        assert!(
            e.body.len() * 10 < page.len(),
            "{name}: {} of {}",
            e.body.len(),
            page.len()
        );
        assert_eq!(decode(&e.body, name, page.len()).unwrap(), page);
        let head = e.head();
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        assert!(head.contains(&format!("content-encoding: {name}\r\n")));
        assert!(head.contains(&format!("content-length: {}\r\n", e.body.len())));
        assert!(head.contains("content-type: application/json\r\n") && head.ends_with("\r\n\r\n"));
    }
    // Not asked, not taken, small, or no smaller: as it is.
    assert!(body(&request(&[]), &page).is_none());
    assert!(body(&request(&[("accept-encoding", "br")]), &page).is_none());
    assert!(body(
        &request(&[("accept-encoding", "zstd")]),
        &page[..MIN_BODY - 1]
    )
    .is_none());
    assert!(body(&request(&[("accept-encoding", "zstd")]), &page[..MIN_BODY]).is_some());
    let mut rng = rand::rngs::StdRng::seed_from_u64(66);
    let noise: Vec<u8> = (0..4000).map(|_| rng.gen()).collect();
    assert!(body(&request(&[("accept-encoding", "zstd, gzip")]), &noise).is_none());
    // A zstd answer needs at most a 1 MiB window, whatever its size.
    let big: Vec<u8> = (0..3 << 20).map(|i| (i % 251) as u8).collect();
    let z = encode(&big, Encoding::Zstd).unwrap();
    assert_eq!(decode(&z, "zstd", big.len()).unwrap(), big);
    let mut small_window = zstd::bulk::Decompressor::new().unwrap();
    small_window
        .set_parameter(zstd::zstd_safe::DParameter::WindowLogMax(WINDOW_LOG))
        .unwrap();
    assert_eq!(
        small_window.decompress(&z, big.len()).unwrap().len(),
        big.len()
    );
    // What a client's decoder refuses: more than it allowed for, another coding.
    let bomb = encode(&vec![0u8; 8 << 20], Encoding::Gzip).unwrap();
    assert!(bomb.len() < 20_000);
    assert!(decode(&bomb, "gzip", 1 << 20).is_err());
    assert!(decode(
        &encode(&vec![0u8; 8 << 20], Encoding::Zstd).unwrap(),
        "zstd",
        1 << 20
    )
    .is_err());
    assert!(decode(&page, "br", 1 << 20).is_err());
    assert!(decode(b"not gzip", "gzip", 1 << 20).is_err());
}

/// The events of the frames fixture: fixed, so the file can be made again.
fn fixture_events() -> Vec<(&'static str, bool, String)> {
    let env = |seq: u64, body: Value| -> String {
        let mut v = json!({"v": 1, "epoch": "9c0e5f7a1b2c3d4e", "seq": seq, "session": "ses_1a2b3c4d5e6f7a8b9",
                           "turn": "trn_9c0e5f7a1b2c3d4e_7", "ts": 1764300000000u64 + seq * 137});
        for (k, x) in body.as_object().unwrap() {
            v[k] = x.clone();
        }
        v.to_string()
    };
    let long: String = (0..300).map(|i| format!("src/file{i}.rs: ok\n")).collect();
    let cut = crate::remote::low::cut(&long).unwrap();
    vec![
        (
            "turn_start",
            true,
            env(
                41,
                json!({"type": "turn_start", "origin": {"kind": "device", "name": "Ray's phone"}}),
            ),
        ),
        (
            "user_message",
            true,
            env(
                42,
                json!({"type": "user_message", "text": "run the tests and fix what fails", "attachments": [], "client_id": "c-7f3a"}),
            ),
        ),
        (
            "reasoning_start (low detail)",
            true,
            env(43, json!({"type": "reasoning_start"})),
        ),
        (
            "a text delta",
            true,
            env(51, json!({"type": "text", "delta": "I'll run"})),
        ),
        (
            "merged text (low detail)",
            true,
            env(
                58,
                json!({"type": "text", "delta": "I'll run the test suite first, then look at whatever fails.", "merged_from": 52}),
            ),
        ),
        (
            "tool_start",
            true,
            env(
                59,
                json!({"type": "tool_start", "id": "toolu_01A9cK2mQx7Lp4Zs", "name": "shell", "input": {"command": "cargo test", "description": "Run the tests"}}),
            ),
        ),
        (
            "tool_output",
            true,
            env(
                60,
                json!({"type": "tool_output", "id": "toolu_01A9cK2mQx7Lp4Zs", "delta": "running 12 tests\ntest a ... ok\n"}),
            ),
        ),
        (
            "a cut tool_end (low detail)",
            true,
            env(
                88,
                json!({"type": "tool_end", "id": "toolu_01A9cK2mQx7Lp4Zs", "name": "shell", "output": cut, "error": false, "truncated": true, "full_bytes": long.len()}),
            ),
        ),
        (
            "permission, with its diff",
            true,
            env(
                90,
                json!({"type": "permission", "id": "perm_3f9a1c", "action": "edit", "resources": ["src/db.rs"], "title": "Edit src/db.rs", "save": ["edit src/**"],
            "origin": {"kind": "device", "name": "Ray's phone"}, "diff": "--- a/src/db.rs\n+++ b/src/db.rs\n@@ -10,3 +10,3 @@\n-    let n = 1;\n+    let n = 2;\n"}),
            ),
        ),
        (
            "prompt_resolved",
            true,
            env(
                91,
                json!({"type": "prompt_resolved", "id": "perm_3f9a1c", "kind": "permission", "reply": "once", "by": {"kind": "device", "name": "Ray's phone"}}),
            ),
        ),
        (
            "text that isn't ASCII",
            true,
            env(95, json!({"type": "text", "delta": "Fertig — 完了 🦀\n"})),
        ),
        (
            "done",
            true,
            env(
                120,
                json!({"type": "done", "error": null, "title": "Fix the failing tests", "usage": {"input": 18234, "output": 912, "cache_read": 16000, "cache_write": 0}}),
            ),
        ),
        (
            "session_status",
            true,
            env(121, json!({"type": "session_status", "busy": false})),
        ),
        (
            "a prompt sent again when a stream opens (no id)",
            false,
            env(
                90,
                json!({"type": "question", "id": "q_77", "origin": {"kind": "terminal", "name": ""},
            "prompts": [{"question": "Which database?", "header": "Database", "options": [{"label": "SQLite", "description": "A file"}], "multiple": false}]}),
            ),
        ),
        (
            "reset (no id)",
            false,
            json!({"v": 1, "session": "ses_1a2b3c4d5e6f7a8b9", "type": "reset", "reason": "gap"})
                .to_string(),
        ),
        (
            "an event compression doesn't shrink, sent as it is",
            true,
            r#"{"k":"q7#Zp!x9"}"#.to_string(),
        ),
    ]
}

/// Not a test: writes the frames fixture again from [`fixture_events`]
/// with this build's encoder. Run on purpose:
/// `TELCHAR_WRITE_FRAMES=1 cargo test -p telchar-core --lib
/// write_the_frames_fixture -- --ignored`. The apps pin a copy, so a
/// change is agreed with them.
#[test]
#[ignore]
fn write_the_frames_fixture() {
    if std::env::var("TELCHAR_WRITE_FRAMES").is_err() {
        return;
    }
    let mut e = Encoder::new().unwrap();
    let mut frames: Vec<Value> = fixture_events()
        .into_iter()
        .map(|(name, id, event)| {
            let f = e.event(event.as_bytes(), id).unwrap();
            json!({"name": name, "id": id, "flags": f[0], "event": event, "frame": to_hex(&f)})
        })
        .collect();
    frames.push(json!({"name": "a ping", "ping": true, "frame": to_hex(&PING)}));
    let framed = |payload: &[u8]| {
        let mut f = vec![COMPRESSED];
        f.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..]);
        f.extend_from_slice(payload);
        to_hex(&f)
    };
    let mut unsized_ = Compressor::new(LEVEL).unwrap();
    unsized_
        .set_parameter(CParameter::ContentSizeFlag(false))
        .unwrap();
    let no_size = framed(&unsized_.compress(b"{}").unwrap());
    let dict = EncoderDictionary::copy(DICTIONARY, LEVEL);
    let mut z = Compressor::with_prepared_dictionary(&dict).unwrap();
    let bomb = framed(&z.compress(&vec![b'a'; MAX_EVENT + 1]).unwrap());
    let refused = json!([
        {"name": "reserved flag bits", "frame": "0400000178", "error": "flags"},
        {"name": "flags on an empty frame", "frame": "01000000", "error": "flags"},
        {"name": "a length over 1 MiB", "frame": "00100001", "error": "too_large"},
        {"name": "a payload that isn't a zstd frame", "frame": "010000027b7d", "error": "corrupt"},
        {"name": "a zstd frame whose header gives no content size", "frame": no_size, "error": "corrupt"},
        {"name": "a small zstd frame that says it decodes to 1 MiB and a byte", "frame": bomb, "error": "too_large"},
    ]);
    let v = json!({
        "about": "Telchar's framed event stream (docs/remote-protocol.md, Compression). Each of frames is one event: flags, a 3-byte big-endian length, the payload. Decoding frame with the dictionary must give exactly event, as bytes. An encoder needn't produce these exact bytes: only decoding is pinned. Each of refused is a frame a client must refuse.",
        "media_type": MEDIA_TYPE,
        "dictionary": {"file": "events-1.dict", "bytes": DICTIONARY.len(), "sha256": DICTIONARY_SHA256, "id": dictionary_id()},
        "frames": frames,
        "refused": refused,
    });
    let to = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/remote/testdata/remote_frames.json"
    );
    std::fs::write(to, serde_json::to_string_pretty(&v).unwrap() + "\n").unwrap();
}

/// The fixture both ends test against: each frame decodes to exactly its
/// event, with the flags it says; each refused frame is refused for the
/// reason it says; and this build's encoder still makes frames that
/// decode to the same events.
#[test]
fn the_fixtures_frames_decode_to_their_events() {
    let f: Value = serde_json::from_str(FIXTURE).unwrap();
    let frames = f["frames"].as_array().unwrap();
    assert!(frames.len() >= 12);
    let mut d = Decoder::new().unwrap();
    let mut e = Encoder::new().unwrap();
    let (mut plain, mut no_id) = (0, 0);
    for fr in frames {
        let bytes = from_hex(fr["frame"].as_str().unwrap());
        let (got, used) = d
            .read(&bytes)
            .unwrap()
            .unwrap_or_else(|| panic!("{}: a whole frame", fr["name"]));
        assert_eq!(used, bytes.len(), "{}", fr["name"]);
        if fr["ping"] == json!(true) {
            assert_eq!(got, Frame::Ping);
            continue;
        }
        let event = fr["event"].as_str().unwrap();
        let id = fr["id"].as_bool().unwrap();
        assert_eq!(
            got,
            Frame::Event {
                id,
                json: event.as_bytes().to_vec()
            },
            "{}",
            fr["name"]
        );
        assert_eq!(json!(bytes[0]), fr["flags"], "{}", fr["name"]);
        assert!(
            serde_json::from_str::<Value>(event).is_ok(),
            "{}",
            fr["name"]
        );
        plain += usize::from(bytes[0] & COMPRESSED == 0);
        no_id += usize::from(!id);
        let again = e.event(event.as_bytes(), id).unwrap();
        assert_eq!(
            decode_one(&again),
            Ok(got),
            "{}: this build's frame",
            fr["name"]
        );
    }
    assert!(
        plain >= 1 && no_id >= 2,
        "one sent as it is, and some without ids"
    );
    assert!(f["refused"].as_array().unwrap().len() >= 6);
    let ours: Vec<(bool, String)> = fixture_events()
        .into_iter()
        .map(|(_, id, ev)| (id, ev))
        .collect();
    let theirs: Vec<(bool, String)> = frames
        .iter()
        .filter(|fr| fr["event"].is_string())
        .map(|fr| {
            (
                fr["id"].as_bool().unwrap(),
                fr["event"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(ours, theirs, "the fixture is fixture_events()");
    for r in f["refused"].as_array().unwrap() {
        let want = match r["error"].as_str().unwrap() {
            "flags" => "Flags",
            "too_large" => "TooLarge",
            "corrupt" => "Corrupt",
            other => panic!("{other}"),
        };
        let got = d.read(&from_hex(r["frame"].as_str().unwrap())).unwrap_err();
        assert!(
            format!("{got:?}").starts_with(want),
            "{}: {got:?}",
            r["name"]
        );
    }
}

/// What frames save, held to: on events the dictionary wasn't trained
/// on, a framed stream is well under the size of the same events as SSE,
/// and the dictionary is what makes small events worth compressing.
#[test]
fn frames_are_much_smaller_than_sse_on_events_it_was_not_trained_on() {
    let events = samples(4, 120);
    let mut e = Encoder::new().unwrap();
    let (mut sse, mut framed, mut small_sse, mut small_framed) = (0, 0, 0, 0);
    for ev in &events {
        let v: Value = serde_json::from_str(ev).unwrap();
        let s = crate::remote::owners::event_frame(&v).len();
        let f = e.event(ev.as_bytes(), true).unwrap().len();
        sse += s;
        framed += f;
        if ev.len() < 300 {
            small_sse += s;
            small_framed += f;
        }
    }
    let (none, raw) = packed(&events, &[]);
    assert!(framed * 100 < sse * 50, "{framed} of {sse}");
    assert!(
        small_framed * 100 < small_sse * 50,
        "small events: {small_framed} of {small_sse}"
    );
    assert!(
        framed * 100 < none * 75,
        "the dictionary: {framed} against {none} without (of {raw})"
    );
}
