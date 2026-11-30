//! Compression for a phone on a poor or metered connection (D64). See
//! `docs/remote-protocol.md` ("Compression") and requirements L19–L20.
//!
//! **The rule: one compression unit never holds more than one event, or
//! what one event would carry.** A stream compressed as a whole would mix
//! what a session shows with text someone else may have written (a web
//! page, a file in a repository), and the sizes of what's sent are
//! visible to the relay and the network: the CRIME and BREACH kind of
//! leak. So:
//!
//! - **An event stream** is sent as frames instead of SSE when the device
//!   asks for [`MEDIA_TYPE`]: a flags byte, a 3-byte length and a
//!   payload, each event a zstd frame of its own ([`Encoder`]). Nothing
//!   carries from one event to the next, so an event's bytes don't depend
//!   on what came before it.
//! - **A fixed dictionary** ([`DICTIONARY`]) of the protocol's own keys
//!   and shapes, with nothing from any session in it, gives small events
//!   back what compressing them one at a time loses.
//! - **A whole answer** is compressed (`Accept-Encoding`: zstd or gzip)
//!   only where the answer is one tool call's output ([`body`]): the tool
//!   output route and the jobs output route. Everything else goes as it
//!   is.

use super::http::Request;
use std::io;
use std::sync::OnceLock;
use zstd::bulk::{Compressor, Decompressor};
use zstd::dict::{DecoderDictionary, EncoderDictionary};
use zstd::zstd_safe::CParameter;

/// The media type of a framed event stream. The `-1` versions the framing
/// and the dictionary together: a change to either is a new type.
pub const MEDIA_TYPE: &str = "application/x-codesmith-events-1";
/// The dictionary every event is compressed with (see
/// `frames_tests.rs` for how it was made).
pub const DICTIONARY: &[u8] = include_bytes!("events-1.dict");
/// Its SHA-256, as the protocol's document publishes it.
pub const DICTIONARY_SHA256: &str =
    "ccd55bf4bffb841437ba5476dce327b743aa7df391673175815082069c1f19cb";
/// zstd's level, for events and for whole answers.
pub const LEVEL: i32 = 3;
/// The most an event's JSON may be: an event's own limit.
pub const MAX_EVENT: usize = 1 << 20;
/// Flag bit 0: the payload is a zstd frame (else the event's JSON).
pub const COMPRESSED: u8 = 1;
/// Flag bit 1: the event has no id, so it doesn't move the cursor.
pub const NO_ID: u8 = 2;
/// A ping: no flags, no payload.
pub const PING: [u8; 4] = [0; 4];
/// A whole answer smaller than this isn't compressed.
pub const MIN_BODY: usize = 1024;
/// The largest window a compressed answer may need to decode: 1 MiB.
pub const WINDOW_LOG: u32 = 20;

fn encoder_dictionary() -> &'static EncoderDictionary<'static> {
    static D: OnceLock<EncoderDictionary<'static>> = OnceLock::new();
    D.get_or_init(|| EncoderDictionary::copy(DICTIONARY, LEVEL))
}

fn decoder_dictionary() -> &'static DecoderDictionary<'static> {
    static D: OnceLock<DecoderDictionary<'static>> = OnceLock::new();
    D.get_or_init(|| DecoderDictionary::copy(DICTIONARY))
}

/// Whether the request asks for a framed stream: its `Accept` lists
/// [`MEDIA_TYPE`] (with a `q` of 0 it doesn't).
pub fn wants_frames(req: &Request) -> bool {
    req.header("accept").is_some_and(|a| {
        a.split(',').any(|item| {
            let mut parts = item.split(';');
            let name = parts.next().unwrap_or("").trim();
            name.eq_ignore_ascii_case(MEDIA_TYPE) && quality(parts) > 0.0
        })
    })
}

/// An item's `q` among its parameters (1 without one, 0 for one that
/// isn't a number from 0 to 1).
fn quality<'a>(params: impl Iterator<Item = &'a str>) -> f32 {
    for p in params {
        let Some((k, v)) = p.split_once('=') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case("q") {
            return v
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|q| (0.0..=1.0).contains(q))
                .unwrap_or(0.0);
        }
    }
    1.0
}

/// The event in an SSE frame the owners made
/// ([`super::owners::frame`]): whether it has an id, and its JSON.
pub fn sse_event(frame: &str) -> Option<(bool, &str)> {
    let has_id = frame.starts_with("id: ");
    let data = match frame.strip_prefix("data: ") {
        Some(d) => d,
        None => frame.split_once("\ndata: ")?.1,
    };
    Some((has_id, data.trim_end_matches('\n')))
}

/// One stream's frames. It keeps a compression context to reuse, and
/// nothing of the events: each is compressed from the dictionary alone.
pub struct Encoder {
    z: Compressor<'static>,
}

impl Encoder {
    pub fn new() -> io::Result<Encoder> {
        let mut z = Compressor::with_prepared_dictionary(encoder_dictionary())?;
        z.set_parameter(CParameter::ChecksumFlag(false))?;
        z.set_parameter(CParameter::ContentSizeFlag(true))?;
        z.set_parameter(CParameter::DictIdFlag(true))?;
        Ok(Encoder { z })
    }

    /// The frame for an event's JSON: compressed when that makes it
    /// smaller, else as it is. `None` for one no frame can carry (over
    /// [`MAX_EVENT`], which no event is).
    pub fn event(&mut self, json: &[u8], has_id: bool) -> Option<Vec<u8>> {
        if json.is_empty() || json.len() > MAX_EVENT {
            return None;
        }
        let id = if has_id { 0 } else { NO_ID };
        let packed = self.z.compress(json).ok().filter(|p| p.len() < json.len());
        let (flags, payload) = match &packed {
            Some(p) => (id | COMPRESSED, p.as_slice()),
            None => (id, json),
        };
        let mut out = Vec::with_capacity(4 + payload.len());
        out.push(flags);
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..]);
        out.extend_from_slice(payload);
        Some(out)
    }

    /// The frame for an SSE frame the owners made.
    pub fn sse(&mut self, frame: &str) -> Option<Vec<u8>> {
        let (has_id, json) = sse_event(frame)?;
        self.event(json.as_bytes(), has_id)
    }
}

/// Why a client refuses a frame, and the stream with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// Flag bits it doesn't know: a change to them comes with a new media
    /// type, never within one.
    Flags(u8),
    /// A payload, or what it decodes to, over [`MAX_EVENT`].
    TooLarge,
    /// A payload that doesn't decode with the dictionary.
    Corrupt,
}

/// What one frame carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Ping,
    /// An event's JSON, and whether it has an id (its own
    /// `<epoch>:<seq>`).
    Event {
        id: bool,
        json: Vec<u8>,
    },
}

/// A client's side: frames back into events (the tests' phone, and what
/// an app's reader does).
pub struct Decoder {
    z: Decompressor<'static>,
}

impl Decoder {
    pub fn new() -> io::Result<Decoder> {
        Ok(Decoder {
            z: Decompressor::with_prepared_dictionary(decoder_dictionary())?,
        })
    }

    /// The first frame of `buf` and how many bytes it took, or `None`
    /// when `buf` doesn't hold a whole frame yet.
    pub fn read(&mut self, buf: &[u8]) -> Result<Option<(Frame, usize)>, FrameError> {
        let Some(head) = buf.get(..4) else {
            return Ok(None);
        };
        let flags = head[0];
        if flags & !(COMPRESSED | NO_ID) != 0 {
            return Err(FrameError::Flags(flags));
        }
        let len = u32::from_be_bytes([0, head[1], head[2], head[3]]) as usize;
        if len > MAX_EVENT {
            return Err(FrameError::TooLarge);
        }
        if len == 0 {
            return match flags {
                0 => Ok(Some((Frame::Ping, 4))),
                f => Err(FrameError::Flags(f)),
            };
        }
        let Some(payload) = buf.get(4..4 + len) else {
            return Ok(None);
        };
        let json = if flags & COMPRESSED != 0 {
            // The frame says its size: a larger one is refused before
            // anything is decoded.
            match zstd::zstd_safe::get_frame_content_size(payload) {
                Ok(Some(n)) if n as usize <= MAX_EVENT => {}
                Ok(Some(_)) => return Err(FrameError::TooLarge),
                _ => return Err(FrameError::Corrupt),
            }
            self.z
                .decompress(payload, MAX_EVENT)
                .map_err(|_| FrameError::Corrupt)?
        } else {
            payload.to_vec()
        };
        Ok(Some((
            Frame::Event {
                id: flags & NO_ID == 0,
                json,
            },
            4 + len,
        )))
    }
}

/// A whole answer's coding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Zstd,
    Gzip,
}

impl Encoding {
    /// Its `Content-Encoding`.
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Zstd => "zstd",
            Encoding::Gzip => "gzip",
        }
    }
}

/// What the request's `Accept-Encoding` takes, of the two the machine
/// has: the one with the higher `q`, zstd when they're level. `None`
/// without the header, or when it takes neither.
pub fn accepted(req: &Request) -> Option<Encoding> {
    let header = req.header("accept-encoding")?;
    let (mut zstd, mut gzip, mut any) = (None, None, None);
    for item in header.split(',') {
        let mut parts = item.split(';');
        let name = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let q = quality(parts);
        match name.as_str() {
            "zstd" => zstd = Some(q),
            "gzip" | "x-gzip" => gzip = Some(q),
            "*" => any = Some(q),
            _ => {}
        }
    }
    let (z, g) = (zstd.or(any).unwrap_or(0.0), gzip.or(any).unwrap_or(0.0));
    match (z > 0.0, g > 0.0) {
        (true, _) if z >= g => Some(Encoding::Zstd),
        (_, true) => Some(Encoding::Gzip),
        _ => None,
    }
}

/// `bytes` in `encoding`: zstd at [`LEVEL`] with a window of at most
/// 2^[`WINDOW_LOG`] and no dictionary, or gzip at level 6.
pub fn encode(bytes: &[u8], encoding: Encoding) -> io::Result<Vec<u8>> {
    match encoding {
        Encoding::Zstd => {
            let mut z = Compressor::new(LEVEL)?;
            z.set_parameter(CParameter::WindowLog(WINDOW_LOG))?;
            z.set_parameter(CParameter::ChecksumFlag(false))?;
            z.compress(bytes)
        }
        Encoding::Gzip => {
            use std::io::Write;
            let mut g = flate2::write::GzEncoder::new(
                Vec::with_capacity(bytes.len() / 4),
                flate2::Compression::new(6),
            );
            g.write_all(bytes)?;
            g.finish()
        }
    }
}

/// A coded answer back into its bytes, at most `limit` of them (the
/// tests' phone, and what an app does).
pub fn decode(bytes: &[u8], encoding: &str, limit: usize) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let too_large = || io::Error::new(io::ErrorKind::InvalidData, "larger than the limit");
    match encoding {
        "zstd" => zstd::bulk::decompress(bytes, limit),
        "gzip" => {
            let mut out = Vec::new();
            flate2::read::GzDecoder::new(bytes)
                .take(limit as u64 + 1)
                .read_to_end(&mut out)?;
            if out.len() > limit {
                return Err(too_large());
            }
            Ok(out)
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "an encoding the machine never sends",
        )),
    }
}

/// A coded answer on its way: one tool call's output, compressed whole.
pub struct Encoded {
    pub status: u16,
    pub encoding: Encoding,
    pub body: Vec<u8>,
}

impl Encoded {
    /// The response's head.
    pub fn head(&self) -> String {
        format!(
            "HTTP/1.1 {} OK\r\ncontent-type: application/json\r\ncontent-encoding: {}\r\ncontent-length: {}\r\nvary: accept-encoding\r\nconnection: close\r\n\r\n",
            self.status,
            self.encoding.name(),
            self.body.len()
        )
    }
}

/// A 200 answer's JSON as the request's `Accept-Encoding` takes it, for
/// the routes whose answer is one tool call's output: coded when it's
/// [`MIN_BODY`] or more and that makes it smaller. `None`: send it as it
/// is.
pub fn body(req: &Request, json: &[u8]) -> Option<Encoded> {
    let encoding = accepted(req)?;
    if json.len() < MIN_BODY {
        return None;
    }
    let body = encode(json, encoding)
        .ok()
        .filter(|b| b.len() < json.len())?;
    Some(Encoded {
        status: 200,
        encoding,
        body,
    })
}

#[cfg(test)]
#[path = "frames_tests.rs"]
pub(super) mod tests;
