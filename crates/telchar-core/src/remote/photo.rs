//! A photo a device uploads (`POST /v1/sessions/{id}/attachments`),
//! checked and cleaned before the machine keeps it.
//!
//! Only JPEG and PNG are taken, told apart by their bytes
//! ([`crate::media::detect`]), never by a `Content-Type`. The whole image
//! is decoded once, after its header's dimensions are checked, so a
//! truncated or corrupt file, or one whose header claims a huge image
//! (a decompression bomb), is refused before anything is kept.
//!
//! The copy kept has no metadata: a JPEG's EXIF (and any GPS position in
//! it), XMP, IPTC and comments, and a PNG's text and `eXIf` chunks, are
//! dropped by walking the file's segments, which leaves the pixels as they
//! were. An EXIF orientation other than upright is applied to the pixels
//! instead, by re-encoding (dropping the tag alone would turn the photo on
//! its side). Bytes after the image's end (a second file stuck on, as a
//! polyglot has) are dropped too.

use image::{ImageDecoder, ImageFormat, ImageReader};
use std::io::Cursor;

/// The most a photo may be, as sent.
pub const MAX_BYTES: usize = super::http::MAX_UPLOAD;
/// The most pixels a photo may have, and the most on either side.
pub const MAX_PIXELS: u64 = 50_000_000;
pub const MAX_SIDE: u32 = 16_384;
/// The quality a re-encoded JPEG (one whose orientation was applied) gets.
const JPEG_QUALITY: u8 = 90;

/// A photo, cleaned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clean {
    /// `image/jpeg` or `image/png`.
    pub mime: &'static str,
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Why a photo was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// 413: over [`MAX_BYTES`], [`MAX_PIXELS`] or [`MAX_SIDE`].
    TooLarge(String),
    /// 415: not a JPEG or PNG, or not one that decodes.
    Unsupported(String),
}

impl Refused {
    pub fn status(&self) -> u16 {
        match self {
            Refused::TooLarge(_) => 413,
            Refused::Unsupported(_) => 415,
        }
    }
    pub fn code(&self) -> &'static str {
        match self {
            Refused::TooLarge(_) => "too_large",
            Refused::Unsupported(_) => "unsupported_type",
        }
    }
    pub fn message(&self) -> &str {
        match self {
            Refused::TooLarge(m) | Refused::Unsupported(m) => m,
        }
    }
}

fn unsupported(m: &str) -> Refused {
    Refused::Unsupported(m.to_string())
}

/// Check and clean `bytes`, a JPEG or PNG.
pub fn clean(bytes: &[u8]) -> Result<Clean, Refused> {
    if bytes.len() > MAX_BYTES {
        return Err(Refused::TooLarge(format!(
            "a photo may be at most {MAX_BYTES} bytes"
        )));
    }
    let (mime, format) = match crate::media::detect(bytes) {
        Some("image/jpeg") => ("image/jpeg", ImageFormat::Jpeg),
        Some("image/png") => ("image/png", ImageFormat::Png),
        _ => {
            return Err(unsupported(
                "only JPEG and PNG photos are taken; re-encode it as a JPEG",
            ))
        }
    };
    // The structure first: a file cut short, or with something stuck on
    // after its end, is found here, and its metadata is dropped.
    let stripped = match format {
        ImageFormat::Jpeg => strip_jpeg(bytes)?,
        _ => strip_png(bytes)?,
    };
    let broken = || unsupported("the photo doesn't decode; it may be cut short or corrupt");
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let mut decoder = match reader.into_decoder() {
        Ok(d) => d,
        Err(image::ImageError::Limits(_)) => return Err(too_many_pixels(None)),
        Err(_) => return Err(broken()),
    };
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return Err(broken());
    }
    if w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(too_many_pixels(Some((w, h))));
    }
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = match image::DynamicImage::from_decoder(decoder) {
        Ok(i) => i,
        Err(image::ImageError::Limits(_)) => return Err(too_many_pixels(Some((w, h)))),
        Err(_) => return Err(broken()),
    };
    if orientation == image::metadata::Orientation::NoTransforms {
        // The structure walk kept the pixels as they were; check the copy
        // kept decodes the same size.
        let (cw, ch) = ImageReader::with_format(Cursor::new(&stripped), format)
            .into_dimensions()
            .map_err(|_| broken())?;
        if (cw, ch) != (w, h) {
            return Err(broken());
        }
        return Ok(Clean {
            mime,
            bytes: stripped,
            width: w,
            height: h,
        });
    }
    img.apply_orientation(orientation);
    let mut out = Vec::new();
    let encoded = match format {
        ImageFormat::Jpeg => {
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
                .encode_image(&img.to_rgb8())
        }
        _ => img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png),
    };
    encoded.map_err(|_| broken())?;
    if out.len() > MAX_BYTES {
        return Err(Refused::TooLarge(format!(
            "the photo, turned upright, is over {MAX_BYTES} bytes; send a smaller one"
        )));
    }
    Ok(Clean {
        mime,
        width: img.width(),
        height: img.height(),
        bytes: out,
    })
}

fn too_many_pixels(dims: Option<(u32, u32)>) -> Refused {
    let what = match dims {
        Some((w, h)) => format!("the photo is {w}×{h}; "),
        None => String::new(),
    };
    Refused::TooLarge(format!(
        "{what}a photo may have at most {MAX_PIXELS} pixels, and {MAX_SIDE} on a side"
    ))
}

fn cut_short() -> Refused {
    unsupported("the photo is cut short or malformed")
}

/// A JPEG without its metadata segments, up to its end-of-image marker.
/// Kept: APP0 (JFIF), APP2 (the ICC colour profile), APP14 (Adobe's
/// colour transform) and everything that decodes the image. Dropped: APP1
/// (EXIF, with any GPS position, and XMP), APP3–APP13 (IPTC among them),
/// APP15 and comments. Fails on a file cut short.
pub fn strip_jpeg(b: &[u8]) -> Result<Vec<u8>, Refused> {
    if !b.starts_with(&[0xff, 0xd8]) {
        return Err(cut_short());
    }
    let mut out = Vec::with_capacity(b.len());
    out.extend_from_slice(&[0xff, 0xd8]);
    let mut i = 2;
    loop {
        if i >= b.len() || b[i] != 0xff {
            return Err(cut_short());
        }
        while i < b.len() && b[i] == 0xff {
            i += 1;
        }
        let Some(&m) = b.get(i) else {
            return Err(cut_short());
        };
        i += 1;
        match m {
            // The end: whatever follows isn't the image's.
            0xd9 => {
                out.extend_from_slice(&[0xff, 0xd9]);
                return Ok(out);
            }
            // Markers without a length.
            0x01 | 0xd0..=0xd7 => out.extend_from_slice(&[0xff, m]),
            0x00 | 0xd8 => return Err(cut_short()),
            _ => {
                let len = match b.get(i..i + 2) {
                    Some(l) => u16::from_be_bytes([l[0], l[1]]) as usize,
                    None => return Err(cut_short()),
                };
                if len < 2 || i + len > b.len() {
                    return Err(cut_short());
                }
                let drop = matches!(m, 0xe1 | 0xe3..=0xed | 0xef | 0xfe);
                if !drop {
                    out.extend_from_slice(&[0xff, m]);
                    out.extend_from_slice(&b[i..i + len]);
                }
                i += len;
                if m == 0xda {
                    // The scan's entropy-coded data runs to the next marker
                    // that isn't a stuffed byte or a restart.
                    let start = i;
                    loop {
                        if i + 1 >= b.len() {
                            return Err(cut_short());
                        }
                        if b[i] == 0xff && !matches!(b[i + 1], 0x00 | 0xd0..=0xd7 | 0xff) {
                            break;
                        }
                        i += 1;
                    }
                    out.extend_from_slice(&b[start..i]);
                }
            }
        }
    }
}

/// A PNG without its text, time and EXIF chunks, up to its `IEND`. Fails on
/// a file cut short.
pub fn strip_png(b: &[u8]) -> Result<Vec<u8>, Refused> {
    const SIG: usize = 8;
    if b.len() < SIG {
        return Err(cut_short());
    }
    let mut out = Vec::with_capacity(b.len());
    out.extend_from_slice(&b[..SIG]);
    let mut i = SIG;
    loop {
        let Some(h) = b.get(i..i + 8) else {
            return Err(cut_short());
        };
        let len = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as usize;
        let kind = [h[4], h[5], h[6], h[7]];
        let end = i
            .checked_add(12)
            .and_then(|n| n.checked_add(len))
            .ok_or_else(cut_short)?;
        if end > b.len() {
            return Err(cut_short());
        }
        if !matches!(&kind, b"tEXt" | b"zTXt" | b"iTXt" | b"eXIf" | b"tIME") {
            out.extend_from_slice(&b[i..end]);
        }
        i = end;
        if &kind == b"IEND" {
            return Ok(out);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A `w`×`h` JPEG of a gradient.
    pub(crate) fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 7])
        });
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80)
            .encode_image(&image::DynamicImage::ImageRgb8(img))
            .unwrap();
        out
    }

    pub(crate) fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([(x % 256) as u8, (y % 256) as u8, 7, 255])
        });
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    /// An EXIF APP1 segment with orientation `o` and a GPS marker string.
    fn exif(o: u16) -> Vec<u8> {
        let mut tiff = b"MM\0\x2a\0\0\0\x08".to_vec();
        tiff.extend_from_slice(&1u16.to_be_bytes());
        tiff.extend_from_slice(&0x0112u16.to_be_bytes());
        tiff.extend_from_slice(&3u16.to_be_bytes());
        tiff.extend_from_slice(&1u32.to_be_bytes());
        tiff.extend_from_slice(&o.to_be_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&0u32.to_be_bytes());
        tiff.extend_from_slice(b"GPSLatitude 37.7749 N");
        let mut body = b"Exif\0\0".to_vec();
        body.extend_from_slice(&tiff);
        let mut seg = vec![0xff, 0xe1];
        seg.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
        seg.extend_from_slice(&body);
        seg
    }

    /// `jpeg` with segments put in just after its SOI.
    fn with_segments(jpeg: &[u8], segs: &[Vec<u8>]) -> Vec<u8> {
        let mut out = jpeg[..2].to_vec();
        for s in segs {
            out.extend_from_slice(s);
        }
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    fn comment(text: &[u8]) -> Vec<u8> {
        let mut seg = vec![0xff, 0xfe];
        seg.extend_from_slice(&((text.len() + 2) as u16).to_be_bytes());
        seg.extend_from_slice(text);
        seg
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn a_jpeg_and_a_png_are_kept_with_their_size() {
        let c = clean(&jpeg(40, 30)).unwrap();
        assert_eq!((c.mime, c.width, c.height), ("image/jpeg", 40, 30));
        let c = clean(&png(5, 7)).unwrap();
        assert_eq!((c.mime, c.width, c.height), ("image/png", 5, 7));
        assert!(image::load_from_memory(&c.bytes).is_ok());
    }

    // EXIF, with its GPS position, and comments go; the pixels stay as
    // they were (no re-encoding when it's upright).
    #[test]
    fn metadata_is_stripped_without_touching_the_pixels() {
        let plain = jpeg(16, 8);
        let tagged = with_segments(&plain, &[exif(1), comment(b"secret note")]);
        let c = clean(&tagged).unwrap();
        assert!(!contains(&c.bytes, b"Exif"), "EXIF dropped");
        assert!(!contains(&c.bytes, b"GPSLatitude"));
        assert!(!contains(&c.bytes, b"secret note"));
        assert_eq!(c.bytes, plain, "the same bytes as without the metadata");
        // An orientation is applied to the pixels, not dropped.
        let turned = with_segments(&plain, &[exif(6)]);
        let c = clean(&turned).unwrap();
        assert_eq!((c.width, c.height), (8, 16), "turned upright");
        assert!(!contains(&c.bytes, b"GPSLatitude"));
        assert!(!contains(&c.bytes, b"Exif"));
    }

    #[test]
    fn png_text_and_exif_chunks_are_dropped() {
        let p = png(4, 4);
        // A tEXt chunk after IHDR (8 + 25 bytes in).
        let mut chunk = Vec::new();
        let data = b"Comment\0<script>alert(1)</script>";
        chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
        chunk.extend_from_slice(b"tEXt");
        chunk.extend_from_slice(data);
        chunk.extend_from_slice(&[0, 0, 0, 0]);
        let mut tagged = p[..33].to_vec();
        tagged.extend_from_slice(&chunk);
        tagged.extend_from_slice(&p[33..]);
        let s = strip_png(&tagged).unwrap();
        assert_eq!(s, p);
        assert!(!contains(&s, b"<script>"));
    }

    // A polyglot: a real image with another file stuck on after its end.
    // What's kept ends where the image does.
    #[test]
    fn bytes_after_the_image_are_dropped() {
        for (img, end) in [
            (jpeg(8, 8), &[0xffu8, 0xd9][..]),
            (png(3, 3), &b"IEND\xae\x42\x60\x82"[..]),
        ] {
            let mut poly = img.clone();
            poly.extend_from_slice(b"PK\x03\x04<html><script>evil()</script></html>");
            let c = clean(&poly).unwrap();
            assert_eq!(c.bytes, img);
            assert!(c.bytes.ends_with(end));
            assert!(!contains(&c.bytes, b"<script>"));
        }
    }

    #[test]
    fn other_types_and_garbage_are_415() {
        let heic = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec();
        let gif = b"GIF89a\x01\0\x01\0\0\0\0;".to_vec();
        let webp = b"RIFF\x1a\0\0\0WEBPVP8 ".to_vec();
        let mp4 = b"\0\0\0\x18ftypisom\0\0\0\0isomiso2".to_vec();
        let pdf = b"%PDF-1.7\n".to_vec();
        for b in [
            heic,
            gif,
            webp,
            mp4,
            pdf,
            b"<html>".to_vec(),
            vec![],
            vec![0xff],
            b"\x89PNG".to_vec(),
        ] {
            assert_eq!(clean(&b).unwrap_err().status(), 415, "{b:?}");
        }
    }

    // A file cut anywhere, a JPEG's header alone, or one with its data
    // garbled, is refused, never kept half.
    #[test]
    fn a_truncated_or_corrupt_image_is_415() {
        for img in [jpeg(32, 32), png(32, 32)] {
            for cut in [3, 20, img.len() / 2, img.len() - 3, img.len() - 1] {
                let r = clean(&img[..cut]);
                assert_eq!(r.unwrap_err().status(), 415, "cut at {cut}");
            }
        }
        // The magic, then garbage.
        let mut g = vec![0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0];
        g.extend_from_slice(&[0x55; 200]);
        assert_eq!(clean(&g).unwrap_err().status(), 415);
        let mut g = b"\x89PNG\r\n\x1a\n".to_vec();
        g.extend_from_slice(&[0x55; 200]);
        assert_eq!(clean(&g).unwrap_err().status(), 415);
    }

    /// A PNG's signature and IHDR claiming `w`×`h`, then a tiny IDAT and
    /// IEND: a file of a few dozen bytes.
    fn png_claiming(w: u32, h: u32) -> Vec<u8> {
        fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let mut c = kind.to_vec();
            c.extend_from_slice(data);
            out.extend_from_slice(&c);
            out.extend_from_slice(&crc32(&c).to_be_bytes());
        }
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = w.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &[0x78, 0x9c, 0x03, 0, 0, 0, 0, 1]);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    fn crc32(b: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &x in b {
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
    }

    /// `jpeg` with its SOF0's dimensions changed to `w`×`h`.
    fn jpeg_claiming(w: u16, h: u16) -> Vec<u8> {
        let mut j = jpeg(8, 8);
        let at = j.windows(2).position(|x| x == [0xff, 0xc0]).unwrap();
        j[at + 5..at + 7].copy_from_slice(&h.to_be_bytes());
        j[at + 7..at + 9].copy_from_slice(&w.to_be_bytes());
        j
    }

    // A decompression bomb: a small file whose header claims a huge image
    // is refused from its header, before anything is decoded.
    #[test]
    fn a_decompression_bomb_is_413_from_its_header() {
        for (b, what) in [
            (png_claiming(100_000, 100_000), "png 100k"),
            (png_claiming(8_000, 8_000), "png 64 MP"),
            (png_claiming(16_385, 10), "png too wide"),
            (jpeg_claiming(65_000, 65_000), "jpeg 65k"),
            (jpeg_claiming(10_000, 6_000), "jpeg 60 MP"),
        ] {
            assert!(b.len() < 4096, "{what}: a small file");
            let started = std::time::Instant::now();
            let r = clean(&b).unwrap_err();
            assert_eq!(r.status(), 413, "{what}: {r:?}");
            assert!(
                started.elapsed() < std::time::Duration::from_secs(5),
                "{what}: not decoded"
            );
        }
        // Within the limits, a header that lies about its data is 415.
        assert_eq!(clean(&png_claiming(100, 100)).unwrap_err().status(), 415);
    }

    #[test]
    fn the_size_limit_is_exact() {
        let mut b = jpeg(8, 8);
        let pad = MAX_BYTES + 1 - b.len();
        b.extend(std::iter::repeat_n(0u8, pad));
        assert_eq!(b.len(), MAX_BYTES + 1);
        assert_eq!(clean(&b).unwrap_err().status(), 413);
        b.pop();
        // Padding after the end is dropped: it's kept, small.
        let c = clean(&b).unwrap();
        assert!(c.bytes.len() < 4096);
    }

    // Bounded property test: no byte string, however mangled from a real
    // photo, panics the cleaner; whatever it keeps decodes, has no EXIF,
    // and is the size it says.
    #[test]
    fn mangled_photos_never_panic() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::StdRng::seed_from_u64(51);
        let seeds = [
            with_segments(&jpeg(12, 9), &[exif(3), comment(b"c")]),
            png(6, 5),
        ];
        for _ in 0..400 {
            let mut b = seeds[rng.gen_range(0..seeds.len())].clone();
            for _ in 0..rng.gen_range(1..6) {
                match rng.gen_range(0..3) {
                    0 if !b.is_empty() => {
                        let i = rng.gen_range(0..b.len());
                        b[i] = rng.gen();
                    }
                    1 if b.len() > 2 => {
                        let n = rng.gen_range(1..b.len());
                        b.truncate(n);
                    }
                    _ => {
                        let i = rng.gen_range(0..=b.len());
                        b.insert(i, rng.gen());
                    }
                }
            }
            if let Ok(c) = clean(&b) {
                let img = image::load_from_memory(&c.bytes).expect("what's kept decodes");
                assert_eq!((img.width(), img.height()), (c.width, c.height));
                assert!(!contains(&c.bytes, b"Exif\0\0"));
            }
        }
    }
}
