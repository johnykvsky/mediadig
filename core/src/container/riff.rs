//! AVI and WAV.

use crate::bits::{le, le16, le32, text};
use crate::codec::{self, Data};
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use crate::{format, tables, tags};
use std::collections::HashMap;

struct Chunk {
    name: [u8; 4],
    start: u64,
    size: u64,
}

fn chunks(source: &Source, start: u64, end: u64) -> impl Iterator<Item = Chunk> {
    let mut at = start;
    std::iter::from_fn(move || {
        if at >= end {
            return None;
        }
        let head = source.exact(at, 8)?;
        let size = u64::from(le32(&head, 4)?);
        let start = at + 8;
        at = start + size + size % 2;
        let name = head[..4].try_into().ok()?;
        Some(Chunk { name, start, size })
    })
}

pub fn parse(source: &Source, report: &mut Report) -> Option<()> {
    match &source.exact(8, 4)?[..] {
        b"WAVE" => wave(source, report),
        b"AVI " => avi(source, report),
        _ => None,
    }
}

/// The names in a LIST of type INFO.
fn info_list(source: &Source, list: &Chunk, general: &mut Stream) {
    let end = list.start + list.size;
    for chunk in chunks(source, list.start + 4, end) {
        let value = text(&source.read(chunk.start, chunk.size.min(1 << 16)));
        let name = crate::bits::latin1(&chunk.name);
        tags::set(general, &name, &value);
    }
}

fn is_info(source: &Source, chunk: &Chunk) -> bool {
    chunk.name == *b"LIST" && source.read(chunk.start, 4) == b"INFO"
}

/// Fills an audio stream from a WAVEFORMATEX structure.
pub fn wave_format(s: &mut Stream, body: &[u8]) -> Option<&'static str> {
    let mut tag = u32::from(le16(body, 0)?);
    let (channels, rate) = (u32::from(le16(body, 2)?), le32(body, 4)?);
    let (bytes, mut depth) = (le32(body, 8)?, le16(body, 14)?);
    let mut kind = if body.len() > 16 {
        "WaveFormatEx"
    } else {
        "PcmWaveformat"
    };
    let mut id = format!("{tag:X}");
    let mut mask = None;
    if tag == 0xFFFE && body.len() >= 40 {
        kind = "WaveFormatExtensible";
        depth = le16(body, 18).filter(|d| *d > 0).unwrap_or(depth);
        mask = le32(body, 20);
        tag = le32(body, 24)?;
        let (b, c) = (le16(body, 28)?, le16(body, 30)?);
        let last: String = body[32..40].iter().map(|b| format!("{b:02X}")).collect();
        id = format!("{tag:08X}-{b:04X}-{c:04X}-{}-{}", &last[..4], &last[4..]);
    }
    let codec = tables::codec("Riff", Kind::Audio, &format!("{tag:X}"));
    let format = match tag {
        0x2000 => "AC-3",
        0x2001 => "DTS",
        0xFF | 0x1600 => "AAC",
        _ => codec.map_or("", |c| c.format),
    };
    s.set("Format", if format.is_empty() { &id } else { format });
    s.set("CodecID", id);
    if let Some(codec) = codec {
        s.set("CodecID/Hint", codec.hint);
        s.set("CodecID/Info", codec.info);
    }
    s.set("Channel(s)", channels);
    s.set("SamplingRate", rate);
    if depth > 0 {
        s.set("BitDepth", depth);
    }
    if tag == 1 || tag == 3 {
        s.set("BitRate_Mode", "CBR");
        s.set("BitRate", u64::from(bytes) * 8);
        s.set("Format_Settings_Endianness", "Little");
        let sign = match (tag, depth) {
            (3, _) => "Float",
            (_, 8) => "Unsigned",
            _ => "Signed",
        };
        s.set("Format_Settings_Sign", sign);
        if mask.is_some() {
            codec::default_layout(s, channels);
        }
    }
    Some(kind)
}

fn wave(source: &Source, report: &mut Report) -> Option<()> {
    report.general_mut().set("Format", "Wave");
    let mut s = Stream::new(Kind::Audio);
    let mut real_size = None;
    for chunk in chunks(source, 12, source.len()) {
        let body = |limit: u64| source.read(chunk.start, chunk.size.min(limit));
        match &chunk.name {
            // Files over 4 GB have their true sizes here.
            b"ds64" => real_size = le(&body(28), 8, 8),
            b"fmt " => {
                let kind = wave_format(&mut s, &body(4096))?;
                report.general_mut().set("Format_Settings", kind);
            }
            b"data" => {
                let size = match (chunk.size, real_size) {
                    (0xFFFF_FFFF, Some(size)) => size,
                    (size, _) => size,
                };
                let size = size.min(source.len() - chunk.start);
                s.set("StreamSize", size);
                if !s.is("Format", "PCM") {
                    let frames = vec![source.read(chunk.start, 64 * 1024)];
                    let config = Vec::new();
                    codec::probe(&mut s, &Data { config, frames });
                }
                if real_size.is_some() {
                    break;
                }
            }
            b"LIST" if is_info(source, &chunk) => {
                info_list(source, &chunk, report.general_mut());
            }
            b"id3 " | b"ID3 " => {
                let _ = tags::id3v2(report, &body(16 << 20));
            }
            b"bext" => {
                let body = body(4096);
                let general = report.general_mut();
                let part = |from: usize, to: usize| body.get(from..to).map(text);
                let date = [part(320, 330), part(330, 338)].map(Option::unwrap_or_default);
                general.set("Description", part(0, 256).unwrap_or_default());
                general.set("Producer", part(256, 288).unwrap_or_default());
                general.set("Encoded_Date", date.join(" ").trim());
            }
            _ => {}
        }
    }
    if s.is("Format", "PCM")
        && let (Some(size), Some(rate)) = (s.number("StreamSize"), s.number("BitRate"))
        && rate > 0.0
    {
        s.set("Duration", format!("{:.0}", size * 8000.0 / rate));
    }
    report.push(s);
    tags::title_is_track(report.general_mut());
    Some(())
}

/// Format and hint for a four character code.
pub fn video_codec(s: &mut Stream, code: &str) {
    let codec = tables::codec("Riff", Kind::Video, code)
        .or_else(|| tables::codec("Riff", Kind::Video, &code.to_uppercase()));
    let format = match code.to_uppercase().as_str() {
        "H264" | "X264" | "AVC1" => "AVC",
        "H265" | "X265" | "HEVC" | "HVC1" => "HEVC",
        "AV01" => "AV1",
        "XVID" | "DIVX" | "DX50" | "FMP4" | "MP4V" => "MPEG-4 Visual",
        _ => codec.map_or(code, |c| c.format),
    };
    s.set("Format", format);
    s.set("CodecID", code);
    if let Some(codec) = codec {
        s.set("CodecID/Hint", codec.hint);
        s.set("CodecID/Info", codec.info);
    }
}

#[derive(Default)]
struct AviTrack {
    head: Vec<u8>,
    format: Vec<u8>,
    name: String,
    index: Vec<u8>,
    data: Data,
    chunks: u64,
    bytes: u64,
}

fn avi(source: &Source, report: &mut Report) -> Option<()> {
    report.general_mut().set("Format", "AVI");
    let mut tracks: Vec<AviTrack> = Vec::new();
    let (mut movie, mut index) = (None, None);
    let mut frame_time = 0;
    for chunk in chunks(source, 12, source.len()) {
        if is_info(source, &chunk) {
            info_list(source, &chunk, report.general_mut());
        }
        match (&chunk.name, &source.read(chunk.start, 4)[..]) {
            (b"LIST", b"hdrl") => {
                let end = chunk.start + chunk.size;
                for part in chunks(source, chunk.start + 4, end) {
                    match &part.name {
                        b"avih" => {
                            let body = source.read(part.start, 56);
                            frame_time = le32(&body, 0)?;
                        }
                        b"LIST" if source.read(part.start, 4) == b"strl" => {
                            tracks.push(avi_track(source, &part));
                        }
                        _ => {}
                    }
                }
            }
            (b"LIST", b"movi") if movie.is_none() => movie = Some(chunk),
            (b"idx1", _) => index = Some(source.read(chunk.start, chunk.size)),
            // The next parts of files over 1 GB; their indexes are found through the first.
            (b"RIFF", _) => break,
            _ => {}
        }
    }
    let (sizes, mut interleaved) = count_chunks(source, &mut tracks, index.as_deref());
    if let Some(movie) = &movie {
        first_chunks(source, movie, &mut tracks);
    }
    interleaved &= sizes;

    let mut settings = Vec::new();
    for (order, track) in tracks.into_iter().enumerate() {
        let _ = add_avi_track(report, track, order, frame_time, &mut settings);
    }
    let general = report.general_mut();
    settings.sort_unstable_by_key(|name| *name != "BitmapInfoHeader");
    general.set("Format_Settings", settings.join(" / "));
    if sizes && general.has("Format") {
        general.set("Interleaved", if interleaved { "Yes" } else { "No" });
    }
    if let Some(title) = general.get("Title").map(str::to_owned) {
        general.set("Movie", title);
    }
    Some(())
}

fn avi_track(source: &Source, list: &Chunk) -> AviTrack {
    let mut track = AviTrack::default();
    for part in chunks(source, list.start + 4, list.start + list.size) {
        let body = source.read(part.start, part.size.min(1 << 20));
        match &part.name {
            b"strh" => track.head = body,
            b"strf" => track.format = body,
            b"strn" => track.name = text(&body),
            b"indx" => track.index = body,
            _ => {}
        }
    }
    track
}

/// "01wb" belongs to track 1.
fn chunk_track(name: &[u8]) -> Option<usize> {
    std::str::from_utf8(name.get(..2)?).ok()?.parse().ok()
}

/// Adds up the chunks of each track from the indexes. Also tells whether audio is spread
/// over the file.
fn count_chunks(source: &Source, tracks: &mut [AviTrack], index: Option<&[u8]>) -> (bool, bool) {
    let mut found = false;
    for track in tracks.iter_mut() {
        // Index of indexes, for large files.
        let (Some(0), Some(count)) = (track.index.get(3), le32(&track.index, 4)) else {
            continue;
        };
        let entries = track
            .index
            .get(24..)
            .unwrap_or_default()
            .as_chunks::<16>()
            .0
            .iter();
        for entry in entries.take(count as usize) {
            let (Some(at), Some(size)) = (le(entry, 0, 8), le32(entry, 8)) else {
                continue;
            };
            let part = source.read(at, u64::from(size));
            let count = le32(&part, 12).unwrap_or(0) as usize;
            let rows = part.get(32..).unwrap_or_default().as_chunks::<8>().0.iter();
            for row in rows.take(count) {
                // The highest bit marks frames that depend on others.
                let size = le32(row, 4).unwrap_or(0) & 0x7FFF_FFFF;
                track.chunks += 1;
                track.bytes += u64::from(size);
                found = true;
            }
        }
    }
    let Some(index) = index else {
        return (found, true);
    };
    let mut order: HashMap<usize, (usize, usize)> = HashMap::new();
    for (at, row) in index.as_chunks::<16>().0.iter().enumerate() {
        let Some(number) = chunk_track(row) else {
            continue;
        };
        let places = order.entry(number).or_insert((at, at));
        places.1 = at;
        if !found && let Some(track) = tracks.get_mut(number) {
            track.chunks += 1;
            track.bytes += u64::from(le32(row, 12).unwrap_or(0));
        }
    }
    let total = index.len() / 16;
    let spread = order.values().all(|(a, b)| (b - a) * 2 >= total);
    (true, spread)
}

fn first_chunks(source: &Source, movie: &Chunk, tracks: &mut [AviTrack]) {
    let mut at = movie.start + 4;
    let end = (movie.start + movie.size).min(at + (32 << 20));
    while at < end && tracks.iter().any(|t| t.data.frames.len() < 8) {
        let Some(head) = source.exact(at, 8) else {
            return;
        };
        if head.starts_with(b"LIST") {
            at += 12;
            continue;
        }
        let size = u64::from(le32(&head, 4).unwrap_or(0));
        if let Some(track) = chunk_track(&head).and_then(|n| tracks.get_mut(n))
            && track.data.frames.len() < 8
            && size > 0
        {
            let frame = source.read(at + 8, size.min(4 << 20));
            track.data.frames.push(frame);
        }
        at += 8 + size + size % 2;
    }
}

fn add_avi_track(
    report: &mut Report,
    mut track: AviTrack,
    order: usize,
    frame_time: u32,
    settings: &mut Vec<&'static str>,
) -> Option<()> {
    let kind = match track.head.get(..4)? {
        b"vids" => Kind::Video,
        b"auds" => Kind::Audio,
        b"txts" => Kind::Text,
        _ => return None,
    };
    let mut s = Stream::new(kind);
    s.set("StreamOrder", order);
    s.set("ID", order);
    s.set("Title", &track.name);
    let (scale, rate) = (le32(&track.head, 20)?, le32(&track.head, 24)?);
    let length = u64::from(le32(&track.head, 32)?);
    if track.bytes > 0 {
        s.set("StreamSize", track.bytes);
    }
    let ms = match (scale, rate) {
        (0, _) | (_, 0) => None,
        _ => Some(length as f64 * f64::from(scale) * 1000.0 / f64::from(rate)),
    };
    s.set("Delay", 0);
    match kind {
        Kind::Video => {
            settings.push("BitmapInfoHeader");
            let code = crate::bits::latin1(track.format.get(16..20)?);
            video_codec(&mut s, code.trim_end_matches('\0'));
            s.set("Width", le32(&track.format, 4)?);
            // Negative: stored from top to bottom.
            s.set("Height", (le32(&track.format, 8)? as i32).unsigned_abs());
            s.set("FrameCount", length);
            match scale {
                0 => codec::avc::set_rate(&mut s, 1_000_000, frame_time.into()),
                _ => codec::avc::set_rate(&mut s, rate.into(), scale.into()),
            }
            track.data.config = track.format.get(40..).unwrap_or_default().to_vec();
            if track.data.config.len() < 4 {
                track.data.config.clear();
            }
            codec::probe(&mut s, &track.data);
        }
        Kind::Audio => {
            settings.push("WaveFormatEx");
            wave_format(&mut s, &track.format)?;
            codec::probe(&mut s, &track.data);
            s.set("Delay_Source", "Stream");
            s.set("Video_Delay", 0);
            interleave(&mut s, report, &track);
        }
        _ => s.set("Format", "Subtitle"),
    }
    if let Some(ms) = ms {
        s.set_new("Duration", format!("{ms:.0}"));
    }
    report.push(s);
    Some(())
}

/// How much audio each chunk holds.
fn interleave(s: &mut Stream, report: &Report, track: &AviTrack) {
    let Some(rate) = s.number("BitRate").filter(|r| *r > 0.0) else {
        return;
    };
    if track.chunks == 0 {
        return;
    }
    if s.is("BitRate_Mode", "CBR") {
        // More precise than the header, which counts in whole chunks.
        s.set(
            "Duration",
            format!("{:.0}", track.bytes as f64 * 8000.0 / rate),
        );
    }
    s.set("Alignment", "Aligned");
    let video = report.of(Kind::Video).next();
    if let Some(fps) = video.and_then(|v| {
        let (num, den) = (v.number("FrameRate_Num")?, v.number("FrameRate_Den")?);
        Some(num / den)
    }) {
        let ms = track.bytes as f64 * 8000.0 / rate / track.chunks as f64;
        s.set(
            "Interleave_VideoFrames",
            format!("{:.2}", ms * fps / 1000.0),
        );
        s.set("Interleave_Duration", format::whole(ms));
    }
}
