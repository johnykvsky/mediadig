//! Ogg with Vorbis, Opus, FLAC, Theora or Speex.

use crate::bits::{be, le, le32};
use crate::codec::{self, Data, avc, flac, xiph};
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use crate::tags;

struct Page {
    first: bool,
    serial: u32,
    /// Parts of packets, and whether each packet ends in it.
    parts: Vec<(Vec<u8>, bool)>,
    len: u64,
}

fn page(source: &Source, at: u64) -> Option<Page> {
    let head = source.exact(at, 27)?;
    if !head.starts_with(b"OggS") {
        return None;
    }
    let count = u64::from(head[26]);
    let sizes = source.exact(at + 27, count)?;
    let total: u64 = sizes.iter().map(|&s| u64::from(s)).sum();
    let body = source.read(at + 27 + count, total);
    let mut parts = Vec::new();
    let (mut start, mut end) = (0, 0);
    for (n, &size) in sizes.iter().enumerate() {
        end = (end + usize::from(size)).min(body.len());
        if size < 255 || n + 1 == sizes.len() {
            parts.push((body[start..end].to_vec(), size < 255));
            start = end;
        }
    }
    Some(Page {
        first: head[5] & 2 != 0,
        serial: le32(&head, 14)?,
        parts,
        len: 27 + count + total,
    })
}

struct Track {
    serial: u32,
    packets: Vec<Vec<u8>>,
    open: bool,
    last: u64,
}

pub fn parse(source: &Source, report: &mut Report) -> Option<()> {
    report.general_mut().set("Format", "Ogg");
    let mut tracks: Vec<Track> = Vec::new();
    let mut at = 0;
    // The headers are the first two or three packets; pictures can make them long.
    while at < 64 << 20 {
        let Some(page) = page(source, at) else { break };
        at += page.len;
        if page.first {
            tracks.push(Track {
                serial: page.serial,
                packets: Vec::new(),
                open: false,
                last: 0,
            });
        }
        let Some(track) = tracks.iter_mut().find(|t| t.serial == page.serial) else {
            continue;
        };
        for (part, ends) in page.parts {
            let count = track.packets.len();
            match track.packets.last_mut() {
                Some(packet) if track.open => packet.extend(part),
                _ if count < 3 => track.packets.push(part),
                _ => {}
            }
            track.open = !ends;
        }
        if tracks.iter().all(|t| t.packets.len() >= 3) {
            break;
        }
    }
    last_positions(source, &mut tracks);
    for track in &tracks {
        let _ = add_track(report, track);
    }
    if report.count(Kind::Video) == 0 {
        tags::title_is_track(report.general_mut());
    }
    Some(())
}

/// The last page of a track tells how long it is.
fn last_positions(source: &Source, tracks: &mut [Track]) {
    let len = source.len().min(256 * 1024);
    let tail = source.len() - len;
    let bytes = source.read(tail, len);
    let mut at = 0;
    while let Some(found) = crate::bits::find(&bytes[at..], b"OggS") {
        at += found;
        if let (Some(granule), Some(serial)) = (le(&bytes, at + 6, 8), le32(&bytes, at + 14))
            && let Some(track) = tracks.iter_mut().find(|t| t.serial == serial)
            // No packet ends on such a page.
            && granule != u64::MAX
        {
            track.last = track.last.max(granule);
        }
        at += 4;
    }
}

fn add_track(report: &mut Report, track: &Track) -> Option<()> {
    let head = track.packets.first()?;
    let second = track.packets.get(1).map_or(&[][..], Vec::as_slice);
    let audio = |format: &str| {
        let mut s = Stream::new(Kind::Audio);
        s.set("Format", format);
        s
    };
    let (mut s, comments) = match &head[..] {
        [0x01, b'v', b'o', b'r', b'b', b'i', b's', ..] => {
            let mut s = audio("Vorbis");
            xiph::vorbis(&mut s, head);
            (s, second.get(7..))
        }
        [b'O', b'p', b'u', b's', b'H', ..] => {
            let mut s = audio("Opus");
            xiph::opus(&mut s, head);
            (s, second.get(8..))
        }
        [0x7F, b'F', b'L', b'A', b'C', ..] => {
            let mut s = audio("FLAC");
            let config = head.get(9..)?.to_vec();
            let frames = Vec::new();
            codec::probe(&mut s, &Data { config, frames });
            (s, second.get(4..))
        }
        [b'S', b'p', b'e', b'e', b'x', ..] => {
            let mut s = audio("Speex");
            s.set("SamplingRate", le32(head, 36)?);
            s.set("Channel(s)", le32(head, 48)?);
            s.set("Compression_Mode", "Lossy");
            (s, Some(second))
        }
        [0x80, b't', b'h', b'e', b'o', b'r', b'a', ..] => (theora(head)?, second.get(7..)),
        _ => return None,
    };
    s.set("ID", track.serial);
    s.set("ID/String", format!("{0} (0x{0:X})", track.serial));
    if s.is("Format", "Theora") {
        // The position is the last key frame and the frames after it.
        let shift = (be(head, 40, 2)? >> 5 & 31) as u32;
        let frames = (track.last >> shift) + (track.last & ((1 << shift) - 1));
        s.set("FrameCount", frames);
    } else if let Some(rate) = s.number("SamplingRate").filter(|r| *r > 0.0) {
        // Opus counts some samples at the start that are not played.
        let opus = s.is("Format", "Opus");
        let skipped = if opus { xiph::pre_skip(head) } else { 0 };
        let samples = track.last.saturating_sub(skipped);
        let ms = samples as f64 * 1000.0 / rate;
        s.set("Duration", crate::format::whole(ms));
    }
    if let Some(comments) = comments {
        let vendor = le32(comments, 0)? as usize;
        let vendor = crate::bits::text(comments.get(4..4 + vendor)?);
        s.set("Encoded_Library", vendor);
        let _ = tags::vorbis_comments(report, comments);
    }
    report.push(s);
    Some(())
}

fn theora(head: &[u8]) -> Option<Stream> {
    let mut s = Stream::new(Kind::Video);
    s.set("Format", "Theora");
    avc::size(&mut s, be(head, 14, 3)?, be(head, 17, 3)?);
    avc::set_rate(&mut s, be(head, 22, 4)?, be(head, 26, 4)?);
    let (x, y) = (be(head, 30, 3)?, be(head, 33, 3)?);
    if x > 0 && y > 0 {
        avc::set_pixel_ratio(&mut s, x as f64 / y as f64);
    }
    s.set("ColorSpace", "YUV");
    s.set("BitDepth", 8);
    s.set("Compression_Mode", "Lossy");
    Some(s)
}

/// Native FLAC files: the same blocks without pages.
pub fn flac_file(source: &Source, report: &mut Report, start: u64) -> Option<()> {
    report.general_mut().set("Format", "FLAC");
    let mut s = Stream::new(Kind::Audio);
    s.set("Format", "FLAC");
    s.set("Compression_Mode", "Lossless");
    s.set("BitRate_Mode", "VBR");
    let mut at = start + 4;
    loop {
        let head = source.exact(at, 4)?;
        let size = be(&head, 1, 3)?;
        let body = source.read(at + 4, size);
        match head[0] & 0x7F {
            0 => {
                let samples = flac::stream_info(&mut s, &body)?;
                let rate = s.number("SamplingRate")?;
                if samples > 0 {
                    s.set("SamplingCount", samples);
                    let ms = samples as f64 * 1000.0 / rate;
                    s.set("Duration", crate::format::whole(ms));
                }
            }
            4 => {
                let vendor = le32(&body, 0).unwrap_or(0) as usize;
                let vendor = body.get(4..4 + vendor).map(crate::bits::text);
                s.set("Encoded_Library", vendor.unwrap_or_default());
                let _ = tags::vorbis_comments(report, &body);
            }
            6 => {
                let _ = tags::flac_picture(report, &body, "FLAC Picture");
            }
            _ => {}
        }
        at += 4 + size;
        if head[0] & 0x80 != 0 {
            break;
        }
    }
    s.set("StreamSize", source.len().saturating_sub(at));
    report.push(s);
    tags::title_is_track(report.general_mut());
    Some(())
}
