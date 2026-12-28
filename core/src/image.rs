//! JPEG, PNG, GIF and WebP.

use crate::bits::{Bits, be16, be32, le, le16, text};
use crate::codec::{avc::chroma_name, vpx};
use crate::exif;
use crate::model::{Kind, Report, Stream};
use crate::source::Source;

pub fn parse(source: &Source, report: &mut Report) -> Option<()> {
    let bytes = source.read(0, source.len());
    if bytes.starts_with(b"GIF8") {
        return gif(&bytes, report);
    }
    let mut stream = Stream::new(Kind::Image);
    probe(&mut stream, &bytes)?;
    let format = stream.get("Format")?.to_owned();
    report.general_mut().set("Format", format);
    let mut size = bytes.len();
    if let Some(comment) = jpeg_comment(&bytes) {
        report.general_mut().set("Comment", comment);
    }
    if let Some(frames) = png_frames(&bytes).filter(|n| *n > 1) {
        let name = "Animation frames".to_owned();
        let shown = Some((name, frames.to_string()));
        stream.extra_as("FrameCount", &frames.to_string(), shown);
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        // Without the notes of the camera and of programs.
        let segments = segments(&bytes);
        let notes = segments.iter().filter(|s| (0xE1..=0xEF).contains(&s.0));
        size -= notes.map(|s| s.1.len() + 4).sum::<usize>();
        stream.set("StreamSize", size);
        report.push(stream);
        for (_, body) in segments.iter().filter(|s| s.0 == 0xE1) {
            if body.starts_with(b"Exif\0\0") {
                let _ = exif::parse(report, body);
            }
        }
        return Some(());
    }
    stream.set("StreamSize", size);
    report.push(stream);
    if let Some((_, body)) = png_chunks(&bytes).iter().find(|c| c.0 == b"eXIf") {
        let _ = exif::parse(report, body);
    }
    Some(())
}

/// Fills an image stream from the bytes of a picture.
pub fn probe(s: &mut Stream, bytes: &[u8]) -> Option<()> {
    match bytes {
        [0xFF, 0xD8, 0xFF, ..] => jpeg(s, bytes),
        [0x89, b'P', b'N', b'G', ..] => png(s, bytes),
        [b'G', b'I', b'F', b'8', ..] => {
            s.set("Format", "GIF");
            s.set("Width", le16(bytes, 6)?);
            s.set("Height", le16(bytes, 8)?);
            s.set("Compression_Mode", "Lossless");
            Some(())
        }
        [b'R', b'I', b'F', b'F', ..] => {
            let still = still_webp(s, bytes);
            s.set("Format", "WebP");
            still
        }
        _ => None,
    }
}

/// The segments of a JPEG up to the picture data: marker and content.
fn segments(bytes: &[u8]) -> Vec<(u8, &[u8])> {
    let mut segments = Vec::new();
    let mut at = 2;
    while let Some(&[0xFF, marker]) = bytes.get(at..at + 2) {
        if marker == 0xFF {
            at += 1;
            continue;
        }
        let Some(len) = be16(bytes, at + 2).map(usize::from) else {
            break;
        };
        let Some(content) = bytes.get(at + 4..at + 2 + len) else {
            break;
        };
        segments.push((marker, content));
        if marker == 0xDA {
            break;
        }
        at += 2 + len;
    }
    segments
}

fn jpeg_comment(bytes: &[u8]) -> Option<String> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let segments = segments(bytes);
    segments.iter().find(|s| s.0 == 0xFE).map(|s| text(s.1))
}

fn jpeg(s: &mut Stream, bytes: &[u8]) -> Option<()> {
    s.set("Format", "JPEG");
    let segments = segments(bytes);
    // All start-of-frame markers, without tables and arithmetic conditions.
    let is_frame = |m: u8| (0xC0..=0xCF).contains(&m) && ![0xC4, 0xC8, 0xCC].contains(&m);
    let (marker, frame) = *segments.iter().find(|s| is_frame(s.0))?;
    s.set("BitDepth", frame.first()?);
    s.set("Height", be16(frame, 1)?);
    s.set("Width", be16(frame, 3)?);
    let lossless = [0xC3, 0xC7, 0xCB, 0xCF].contains(&marker);
    let mode = if lossless { "Lossless" } else { "Lossy" };
    s.set("Compression_Mode", mode);
    // Adobe files say whether three components are RGB, and four CMYK.
    let adobe = segments.iter().find(|s| s.0 == 0xEE);
    let transform = adobe
        .filter(|s| s.1.starts_with(b"Adobe"))
        .and_then(|s| s.1.get(11).copied());
    let color = match (frame.get(5)?, transform) {
        (1, _) => "Y",
        (3, Some(0)) => "RGB",
        (3, _) => "YUV",
        (4, Some(2)) => "YCCK",
        (4, _) => "CMYK",
        _ => "",
    };
    s.set("ColorSpace", color);
    if color == "YUV" {
        let factor = |at: usize| frame.get(at).map(|b| (b >> 4, b & 15));
        let ((h, v), (chroma_h, chroma_v)) = (factor(7)?, factor(10)?);
        let chroma = match (h / chroma_h.max(1), v / chroma_v.max(1)) {
            (1, 1) => "4:4:4",
            (2, 1) => "4:2:2",
            (2, 2) => chroma_name(1),
            (1, 2) => "4:4:0",
            (4, 1) => "4:1:1",
            _ => "",
        };
        s.set("ChromaSubsampling", chroma);
    }
    Some(())
}

fn png_chunks(bytes: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut chunks = Vec::new();
    let mut at = 8;
    while let Some(len) = be32(bytes, at) {
        let end = at + 8 + len as usize;
        let (Some(name), Some(body)) = (bytes.get(at + 4..at + 8), bytes.get(at + 8..end)) else {
            break;
        };
        chunks.push((name, body));
        at = end + 4;
    }
    chunks
}

fn png_frames(bytes: &[u8]) -> Option<u32> {
    if !bytes.starts_with(b"\x89PNG") {
        return None;
    }
    let chunks = png_chunks(bytes);
    be32(chunks.iter().find(|c| c.0 == b"acTL")?.1, 0)
}

fn png(s: &mut Stream, bytes: &[u8]) -> Option<()> {
    s.set("Format", "PNG");
    let chunks = png_chunks(bytes);
    let (_, head) = chunks.first().filter(|c| c.0 == b"IHDR")?;
    let (width, height) = (be32(head, 0)?, be32(head, 4)?);
    let (depth, color) = (*head.get(8)?, *head.get(9)?);
    s.set("Width", width);
    s.set("Height", height);
    s.set("Format_Compression", "Deflate");
    s.set("Format_Settings_Packing", "Linear");
    s.set("Compression_Mode", "Lossless");
    s.set("BitDepth", depth);
    let transparent = chunks.iter().any(|c| c.0 == b"tRNS");
    let space = match color {
        0 => "Y",
        3 if transparent => "RGBA",
        2 | 3 => "RGB",
        4 => "YA",
        6 => "RGBA",
        _ => "",
    };
    s.set("ColorSpace", space);
    let mut pixel = 1.0;
    if let Some((_, shape)) = chunks.iter().find(|c| c.0 == b"pHYs") {
        let (x, y) = (be32(shape, 0)?, be32(shape, 4)?);
        if x > 0 && y > 0 {
            pixel = f64::from(y) / f64::from(x);
        }
    }
    if height > 0 {
        s.set("PixelAspectRatio", format!("{pixel:.3}"));
        let ratio = f64::from(width) * pixel / f64::from(height);
        s.set("DisplayAspectRatio", format!("{ratio:.3}"));
    }
    Some(())
}

/// A moving picture made of frames with their own times.
fn animation(s: &mut Stream, frames: usize, ms: u64) {
    s.set("FrameCount", frames);
    if ms > 0 {
        s.set("Duration", ms);
        crate::codec::avc::set_rate(s, frames as u64 * 1000, ms);
    }
}

fn gif(bytes: &[u8], report: &mut Report) -> Option<()> {
    report.general_mut().set("Format", "GIF");
    let mut frames: Vec<u64> = Vec::new();
    let mut data = 0;
    let (mut delay, mut repeat) = (0, None);
    let palette = |flags: u8| match flags & 0x80 {
        0 => 0,
        _ => 3 << ((flags & 7) + 1),
    };
    let mut at = 13 + palette(*bytes.get(10)?);
    let start = at;
    while let Some(&kind) = bytes.get(at) {
        match kind {
            0x21 => {
                let label = bytes.get(at + 1).copied().unwrap_or(0);
                if label == 0xF9 {
                    delay = u64::from(le16(bytes, at + 4).unwrap_or(0)) * 10;
                }
                if label == 0xFF && bytes.get(at + 3..at + 14) == Some(b"NETSCAPE2.0") {
                    repeat = le16(bytes, at + 16);
                }
                at += 2;
            }
            0x2C => {
                frames.push(delay);
                at += 11 + palette(*bytes.get(at + 9)?);
            }
            _ => break,
        }
        // Blocks with a size each, up to an empty one.
        while let Some(&size) = bytes.get(at) {
            at += 1 + usize::from(size);
            if size == 0 {
                break;
            }
        }
        data = at.min(bytes.len()) - start;
    }
    let kind = if frames.len() > 1 {
        Kind::Video
    } else {
        Kind::Image
    };
    let mut s = Stream::new(kind);
    probe(&mut s, bytes)?;
    s.set("Format_Profile", text(bytes.get(3..6)?));
    if kind == Kind::Video {
        animation(&mut s, frames.len(), frames.iter().sum());
        s.set("StreamSize", data);
        if let Some(repeat) = repeat {
            let count = match repeat {
                0 => "Unlimited".to_owned(),
                n => n.to_string(),
            };
            s.extra("RepeatCount", count);
        }
    }
    report.push(s);
    Some(())
}

/// The chunks of a RIFF file: name and content.
fn riff_chunks(bytes: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut chunks = Vec::new();
    let mut at = 0;
    while let Some(len) = le(bytes, at + 4, 4).map(|v| v as usize) {
        let start = at + 8;
        let Some(end) = start.checked_add(len).filter(|e| *e <= bytes.len()) else {
            break;
        };
        chunks.push((&bytes[at..at + 4], &bytes[start..end]));
        at = end + len % 2;
    }
    chunks
}

fn webp_picture(s: &mut Stream, name: &[u8], body: &[u8]) -> Option<()> {
    if name == b"VP8L" {
        let mut fields = le(body, 1, 4)?;
        s.set("Width", (fields & 0x3FFF) + 1);
        fields >>= 14;
        s.set("Height", (fields & 0x3FFF) + 1);
        let alpha = fields >> 14 & 1 == 1;
        s.set("ColorSpace", if alpha { "RGBA" } else { "RGB" });
        s.set("BitDepth", 8);
        s.set("Compression_Mode", "Lossless");
        s.set("Format", "WebP");
        return Some(());
    }
    s.set("Format", "VP8");
    s.set("BitDepth", 8);
    s.set("Compression_Mode", "Lossy");
    s.set("ColorSpace", "YUV");
    if body.get(3..6)? == [0x9D, 0x01, 0x2A] {
        s.set("Width", le16(body, 6)? & 0x3FFF);
        s.set("Height", le16(body, 8)? & 0x3FFF);
    }
    Some(())
}

fn still_webp(s: &mut Stream, bytes: &[u8]) -> Option<()> {
    let chunks = riff_chunks(bytes.get(12..)?);
    let picture = chunks
        .iter()
        .find(|c| c.0.starts_with(b"VP8") && c.0 != b"VP8X");
    let (name, body) = picture?;
    webp_picture(s, name, body)?;
    if chunks.iter().any(|c| c.0 == b"ALPH") {
        s.set("ColorSpace", "YUVA");
    }
    Some(())
}

pub fn webp(source: &Source, report: &mut Report) -> Option<()> {
    let bytes = source.read(0, source.len());
    report.general_mut().set("Format", "WebP");
    let chunks = riff_chunks(bytes.get(12..)?);
    let frames: Vec<&[u8]> = chunks
        .iter()
        .filter(|c| c.0 == b"ANMF")
        .map(|c| c.1)
        .collect();
    if frames.is_empty() {
        let mut s = Stream::new(Kind::Image);
        still_webp(&mut s, &bytes)?;
        report.push(s);
        if let Some((_, body)) = chunks.iter().find(|c| c.0 == b"EXIF") {
            let _ = exif::parse(report, body);
        }
        return Some(());
    }
    let mut s = Stream::new(Kind::Video);
    s.set("Format", "WebP");
    let extended = chunks.iter().find(|c| c.0 == b"VP8X")?.1;
    let alpha = Bits::new(extended).u(8)? & 0x10 != 0;
    let inner = riff_chunks(frames[0].get(16..)?);
    if let Some((name, body)) = inner.iter().find(|c| c.0.starts_with(b"VP8")) {
        if *name == b"VP8 " {
            let _ = vpx::vp8(&mut s, body);
            s.set("Format", "VP8");
            s.set("ColorSpace", if alpha { "YUVA" } else { "YUV" });
        } else {
            webp_picture(&mut s, name, body)?;
        }
    }
    s.set("Width", le(extended, 4, 3)? + 1);
    s.set("Height", le(extended, 7, 3)? + 1);
    let ms = frames.iter().filter_map(|f| le(f, 12, 3)).sum();
    animation(&mut s, frames.len(), ms);
    let same = frames.iter().all(|f| le(f, 12, 3) == le(frames[0], 12, 3));
    s.set("FrameRate_Mode", if same { "CFR" } else { "VFR" });
    let size: usize = frames.iter().map(|f| f.len()).sum();
    s.set("StreamSize", size);
    report.push(s);
    Some(())
}
