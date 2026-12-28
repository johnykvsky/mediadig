//! Matroska and WebM.

use crate::bits::{be, text};
use crate::codec::{self, Data, color};
use crate::format;
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use crate::{tables, tags};

mod id {
    pub const SEGMENT: u32 = 0x1853_8067;
    pub const SEEK_HEAD: u32 = 0x114D_9B74;
    pub const INFO: u32 = 0x1549_A966;
    pub const TRACKS: u32 = 0x1654_AE6B;
    pub const CLUSTER: u32 = 0x1F43_B675;
    pub const TAGS: u32 = 0x1254_C367;
    pub const CHAPTERS: u32 = 0x1043_A770;
    pub const ATTACHMENTS: u32 = 0x1941_A469;
    pub const CUES: u32 = 0x1C53_BB6B;
}

/// Frames are looked for in this many bytes of clusters at most.
const MAX_SCAN: u64 = 64 * 1024 * 1024;

/// A variable length number. Ids keep the bits that mark the length.
fn vint(bytes: &[u8], keep: bool) -> Option<(u64, usize)> {
    let len = bytes.first()?.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let value = be(bytes, 0, len)?;
    let mask = (1u64 << (7 * len)) - 1;
    if keep {
        return Some((value, len));
    }
    let value = value & mask;
    // All ones: the size is not known.
    Some((if value == mask { u64::MAX } else { value }, len))
}

/// Id, content and the rest behind it.
fn element(bytes: &[u8]) -> Option<(u32, &[u8], &[u8])> {
    let (id, id_len) = vint(bytes, true)?;
    let (size, size_len) = vint(bytes.get(id_len..)?, false)?;
    let rest = &bytes[id_len + size_len..];
    let len = usize::try_from(size).unwrap_or(usize::MAX).min(rest.len());
    let (body, rest) = rest.split_at(len);
    Some((u32::try_from(id).ok()?, body, rest))
}

fn elements(mut bytes: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    std::iter::from_fn(move || {
        let (id, body, rest) = element(bytes)?;
        bytes = rest;
        Some((id, body))
    })
}

fn child(bytes: &[u8], id: u32) -> Option<&[u8]> {
    elements(bytes).find(|e| e.0 == id).map(|e| e.1)
}

fn number(bytes: &[u8]) -> u64 {
    be(bytes, 0, bytes.len().min(8)).unwrap_or(0)
}

fn float(bytes: &[u8]) -> f64 {
    match bytes.len() {
        4 => f64::from(f32::from_bits(number(bytes) as u32)),
        8 => f64::from_bits(number(bytes)),
        _ => 0.0,
    }
}

struct Track {
    number: u64,
    uid: u64,
    stream: Stream,
    data: Data,
    /// Bytes removed from the start of every frame.
    prefix: Vec<u8>,
    /// Frames are compressed or encrypted in a way that is not read here.
    opaque: bool,
    wanted: usize,
    dolby: Vec<u8>,
}

/// Head of an element in the file: id, start of the content, size.
fn head(source: &Source, at: u64) -> Option<(u32, u64, u64)> {
    let bytes = source.read(at, 12);
    let (id, id_len) = vint(&bytes, true)?;
    let (size, size_len) = vint(bytes.get(id_len..)?, false)?;
    Some((
        u32::try_from(id).ok()?,
        at + (id_len + size_len) as u64,
        size,
    ))
}

pub fn parse(source: &Source, report: &mut Report) -> Option<()> {
    let (_, start, size) = head(source, 0)?;
    let ebml = source.read(start, size.min(4096));
    let general = report.general_mut();
    let kind = child(&ebml, 0x4282).map(text).unwrap_or_default();
    general.set("Format", if kind == "webm" { "WebM" } else { "Matroska" });
    general.set("Format_Version", child(&ebml, 0x4287).map_or(1, number));

    let mut at = start.checked_add(size)?;
    let segment = loop {
        let (id, start, size) = head(source, at)?;
        if id == id::SEGMENT {
            break start;
        }
        at = start.checked_add(size)?;
    };

    let mut tracks: Vec<Track> = Vec::new();
    let mut later: Vec<u64> = Vec::new();
    let mut parts: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut done: Vec<u64> = Vec::new();
    let mut clusters = None;
    let mut at = segment;
    let mut cues = false;
    while let Some((id, start, size)) = head(source, at) {
        done.push(at);
        cues |= id == id::CUES;
        match id {
            id::CLUSTER => {
                clusters.get_or_insert(at);
                // The list at the start tells where the rest is.
                if !later.is_empty() || size == u64::MAX {
                    break;
                }
            }
            id::SEEK_HEAD => {
                for (_, seek) in elements(&source.read(start, size)) {
                    if let Some(place) = child(seek, 0x53AC).map(number) {
                        later.push(segment.saturating_add(place));
                    }
                }
            }
            id::INFO | id::TRACKS | id::TAGS | id::CHAPTERS | id::ATTACHMENTS => {
                parts.push((id, source.read(start, size)));
            }
            _ => {}
        }
        let Some(next) = start.checked_add(size) else {
            break;
        };
        at = next;
    }
    for at in later {
        if done.contains(&at) {
            continue;
        }
        done.push(at);
        let Some((id, start, size)) = head(source, at) else {
            continue;
        };
        cues |= id == id::CUES;
        if [
            id::INFO,
            id::TRACKS,
            id::TAGS,
            id::CHAPTERS,
            id::ATTACHMENTS,
        ]
        .contains(&id)
        {
            parts.push((id, source.read(start, size)));
        }
    }
    report
        .general_mut()
        .set("IsStreamable", if cues { "Yes" } else { "No" });
    for (id, body) in &parts {
        match *id {
            id::INFO => info(report.general_mut(), body),
            id::TRACKS if tracks.is_empty() => {
                let entries = elements(body).filter(|e| e.0 == 0xAE).enumerate();
                tracks.extend(entries.filter_map(|(order, e)| track(e.1, order)));
            }
            _ => {}
        }
    }
    if let Some(at) = clusters {
        read_frames(source, at, &mut tracks);
    }
    for (_, body) in parts.iter().filter(|p| p.0 == id::TAGS) {
        for (_, tag) in elements(body).filter(|e| e.0 == 0x7373) {
            read_tag(report.general_mut(), &mut tracks, tag);
        }
    }
    let whole = report.general().get("Duration").map(str::to_owned);
    for mut track in tracks {
        codec::probe(&mut track.stream, &track.data);
        if !track.dolby.is_empty() {
            let _ = color::dolby_vision(&mut track.stream, &track.dolby);
        }
        let s = &mut track.stream;
        if s.kind != Kind::Text {
            s.set("Delay", 0);
            s.set("Delay_Source", "Container");
            if let Some(whole) = &whole {
                s.set_new("Duration", whole);
            }
            if s.kind == Kind::Audio {
                s.set("Video_Delay", 0);
            }
        }
        report.push(track.stream);
    }
    if report.count(Kind::Video) == 0 {
        for s in &mut report.streams {
            s.remove("Video_Delay");
        }
        tags::title_is_track(report.general_mut());
    } else if let Some(title) = report.general().get("Title").map(str::to_owned) {
        report.general_mut().set("Movie", title);
    }
    for (id, body) in &parts {
        match *id {
            id::CHAPTERS => chapters(report, body),
            id::ATTACHMENTS => attachments(report, body),
            _ => {}
        }
    }
    Some(())
}

fn info(general: &mut Stream, body: &[u8]) {
    let scale = child(body, 0x2AD7B1).map_or(1_000_000, number);
    for (id, value) in elements(body) {
        match id {
            0x73A4 if value.len() == 16 => {
                let uid = value.iter().fold(0u128, |sum, &b| sum << 8 | u128::from(b));
                general.set("UniqueID", uid);
                general.set("UniqueID/String", format!("{uid} (0x{uid:032X})"));
            }
            0x4489 => {
                let ms = float(value) * scale as f64 / 1e6;
                if ms.is_finite() && ms > 0.0 {
                    general.set("Duration", format!("{ms:.0}"));
                }
            }
            0x7BA9 => general.set("Title", text(value)),
            0x4D80 => general.set("Encoded_Library", text(value)),
            0x5741 => general.set("Encoded_Application", text(value)),
            0x4461 => {
                // Nanoseconds since 2001.
                let seconds = number(value) as i64 / 1_000_000_000 + 978_307_200;
                general.set("Encoded_Date", format::date(seconds));
            }
            _ => {}
        }
    }
}

fn track(body: &[u8], order: usize) -> Option<Track> {
    let kind = match number(child(body, 0x83)?) {
        1 => Kind::Video,
        2 => Kind::Audio,
        0x11 => Kind::Text,
        _ => return None,
    };
    let mut s = Stream::new(kind);
    s.set("StreamOrder", order);
    let mut t = Track {
        number: 0,
        uid: 0,
        stream: Stream::new(kind),
        data: Data::default(),
        prefix: Vec::new(),
        opaque: false,
        wanted: if kind == Kind::Text { 0 } else { 8 },
        dolby: Vec::new(),
    };
    let codec_id = child(body, 0x86).map(text).unwrap_or_default();
    codec_format(&mut s, &codec_id);
    if s.is("Format", "MPEG Video") {
        t.wanted = 40;
    }
    s.set("Default", "Yes");
    s.set("Forced", "No");
    let mut language = Some("eng".to_owned());
    for (id, value) in elements(body) {
        match id {
            0xD7 => t.number = number(value),
            0x73C5 => t.uid = number(value),
            0x88 if number(value) == 0 => s.set("Default", "No"),
            0x55AA if number(value) != 0 => s.set("Forced", "Yes"),
            0xB9 if number(value) == 0 => s.set("Disabled", "Yes"),
            0x536E => s.set("Title", text(value)),
            0x22B59C => language = Some(text(value)),
            0x63A2 => t.data.config = value.to_vec(),
            0x23E383 => {
                let nanoseconds = number(value);
                if kind == Kind::Video && nanoseconds > 0 {
                    s.set("FrameRate_Mode", "CFR");
                    frame_rate(&mut s, nanoseconds);
                }
            }
            0xE0 if kind == Kind::Video => video(&mut s, value),
            0xE1 if kind == Kind::Audio => audio(&mut s, value),
            0x41E4 if kind == Kind::Video => {
                // Dolby Vision setup is an addition to the frames.
                if let Some(extra) = child(value, 0x41ED)
                    && matches!(child(value, 0x41E7), Some(b"dvcC" | b"dvvC" | b"dvwC"))
                {
                    t.dolby = extra.to_vec();
                }
            }
            0x6D80 => {
                for (_, encoding) in elements(value) {
                    let packed = child(encoding, 0x5034);
                    match packed.map(|p| (child(p, 0x4254).map_or(0, number), p)) {
                        Some((3, packed)) => {
                            t.prefix = child(packed, 0x4255).unwrap_or_default().to_vec();
                        }
                        _ => t.opaque = true,
                    }
                }
            }
            _ => {}
        }
    }
    // The newer element has a full language tag and wins.
    if let Some(tag) = child(body, 0x22B59D) {
        language = Some(text(tag));
    }
    s.set(
        "Language",
        tables::language_code(&language.unwrap_or_default()),
    );
    s.set("ID", t.number);
    if t.uid > 0 {
        s.set("UniqueID", t.uid);
    }
    if codec_id == "V_MS/VFW/FOURCC" && kind == Kind::Video {
        // The setup is a Windows bitmap header.
        let code = t.data.config.get(16..20).map(crate::bits::latin1);
        let code = code.unwrap_or_default();
        super::riff::video_codec(&mut s, &code);
        s.set("CodecID", format!("{codec_id} / {code}"));
        t.data.config = t.data.config.get(40..).unwrap_or_default().to_vec();
    } else if codec_id == "A_MS/ACM" && kind == Kind::Audio {
        let config = std::mem::take(&mut t.data.config);
        let _ = super::riff::wave_format(&mut s, &config);
        let id = s.get("CodecID").unwrap_or_default().to_owned();
        s.set("CodecID", format!("{codec_id} / {id}"));
    }
    if kind == Kind::Audio && codec_id.starts_with("A_PCM") {
        pcm(&mut s, &codec_id);
    }
    t.stream = s;
    Some(t)
}

/// Frame rate from the length of a frame, as the fraction that was meant.
fn frame_rate(s: &mut Stream, nanoseconds: u64) {
    let rate = 1e9 / nanoseconds as f64;
    for (scale, den) in [(1.0, 1), (1.001, 1001)] {
        let whole = (rate * scale).round();
        if whole >= 1.0 && (rate * scale - whole).abs() < 0.0005 * whole / 10.0 {
            let num = if den == 1 { whole } else { whole * 1000.0 };
            s.set("FrameRate_Num", num);
            s.set("FrameRate_Den", den);
            return;
        }
    }
    s.set("FrameRate", format!("{rate:.3}"));
}

fn codec_format(s: &mut Stream, codec_id: &str) {
    s.set("CodecID", codec_id);
    let codec = tables::codec("Matroska", s.kind, codec_id);
    let format = match codec_id {
        id if id.starts_with("A_AAC") => "AAC",
        "A_FLAC" => "FLAC",
        "S_TEXT/WEBVTT" | "D_WEBVTT/SUBTITLES" => "WebVTT",
        id if id.starts_with("A_DTS") => "DTS",
        id => codec.map_or(id, |c| c.format),
    };
    s.set("Format", format);
    if let Some(codec) = codec {
        s.set("CodecID/Info", codec.info);
        s.set("CodecID/Hint", codec.hint);
    }
    if matches!(format, "ASS" | "SSA") {
        s.set("Compression_Mode", "Lossless");
    }
}

fn pcm(s: &mut Stream, codec_id: &str) {
    let (order, sign) = match codec_id {
        "A_PCM/INT/BIG" => ("Big", "Signed"),
        "A_PCM/FLOAT/IEEE" => ("Little", "Float"),
        _ => ("Little", "Signed"),
    };
    s.set("Format_Settings_Endianness", order);
    s.set("Format_Settings_Sign", sign);
    s.set("BitRate_Mode", "CBR");
    let parts = ["SamplingRate", "Channel(s)", "BitDepth"].map(|name| s.number(name));
    if let [Some(rate), Some(channels), Some(depth)] = parts {
        s.set("BitRate", rate * channels * depth);
    }
}

fn video(s: &mut Stream, body: &[u8]) {
    let value = |id| child(body, id).map(number).filter(|v| *v > 0);
    let crop = |a, b| value(a).unwrap_or(0) + value(b).unwrap_or(0);
    let width = value(0xB0).map(|w| w.saturating_sub(crop(0x54CC, 0x54DD)));
    let height = value(0xBA).map(|h| h.saturating_sub(crop(0x54AA, 0x54BB)));
    let (Some(width), Some(height)) = (width, height) else {
        return;
    };
    s.set("Width", width);
    s.set("Height", height);
    if let (Some(shown_width), Some(shown_height)) = (value(0x54B0), value(0x54BA)) {
        let ratio = shown_width as f64 / shown_height as f64;
        let pixel = ratio * height as f64 / width as f64;
        // Rounded sizes are not a different shape.
        let pixel = if (pixel - 1.0).abs() < 0.004 {
            1.0
        } else {
            pixel
        };
        s.set("PixelAspectRatio", format!("{pixel:.3}"));
    }
    if value(0x9A) == Some(1) {
        s.set_new("ScanType", "Interlaced");
    }
    if value(0x53B8).is_some_and(|mode| mode > 0) {
        s.set("MultiView_Count", 2);
    }
    let Some(colour) = child(body, 0x55B0) else {
        return;
    };
    let from = color::From::Container;
    let value = |id| child(colour, id).map_or(2, |v| number(v) as u32);
    color::description(s, [value(0x55BB), value(0x55BA), value(0x55B1)], from);
    match value(0x55B9) {
        1 if child(colour, 0x55B9).is_some() => color::range(s, false, from),
        2 if child(colour, 0x55B9).is_some() => color::range(s, true, from),
        _ => {}
    }
    let level = |id| child(colour, id).map_or(0, |v| number(v) as u32);
    color::light_level(s, level(0x55BC), level(0x55BD), from);
    if let Some(screen) = child(colour, 0x55D0) {
        let value = |id| child(screen, id).map_or(0.0, float);
        let point = |id| (value(id) * 50_000.0).round() as u16;
        let points = [
            0x55D3, 0x55D4, 0x55D5, 0x55D6, 0x55D1, 0x55D2, 0x55D7, 0x55D8,
        ]
        .map(point);
        let light = |id| (value(id) * 10_000.0).round() as u32;
        color::mastering(s, points, light(0x55D9), light(0x55DA), from);
    }
}

fn audio(s: &mut Stream, body: &[u8]) {
    let rate = child(body, 0x78B5)
        .or(child(body, 0xB5))
        .map_or(8000.0, float);
    if rate >= 1.0 {
        s.set("SamplingRate", format!("{rate:.0}"));
    }
    s.set("Channel(s)", child(body, 0x9F).map_or(1, number));
    if let Some(depth) = child(body, 0x6264).map(number).filter(|d| *d > 0) {
        s.set("BitDepth", depth);
    }
}

/// Collects the first frames of each track.
fn read_frames(source: &Source, mut at: u64, tracks: &mut [Track]) {
    let end = at.saturating_add(MAX_SCAN);
    let missing = |tracks: &[Track]| {
        let full = |t: &Track| t.opaque || t.data.frames.len() >= t.wanted;
        !tracks.iter().all(full)
    };
    while at < end && missing(tracks) {
        let Some((id, start, size)) = head(source, at) else {
            return;
        };
        let next = start.saturating_add(size);
        match id {
            // Go inside. This also works for clusters of unknown size.
            id::CLUSTER | 0xA0 => {
                at = start;
                continue;
            }
            0xA3 | 0xA1 => {
                let block = source.read(start, size.min(4 << 20));
                let _ = add_frame(tracks, &block);
            }
            _ => {}
        }
        at = next;
    }
}

fn add_frame(tracks: &mut [Track], block: &[u8]) -> Option<()> {
    let (number, len) = vint(block, false)?;
    let track = tracks.iter_mut().find(|t| t.number == number)?;
    if track.opaque || track.data.frames.len() >= track.wanted {
        return None;
    }
    let laced = block.get(len + 2)? & 6 != 0;
    let mut frame = track.prefix.clone();
    let content = block.get(len + 3..)?;
    if laced {
        // Several small audio frames; the parsers look for the first mark themselves.
        frame.clear();
    }
    frame.extend(content);
    track.data.frames.push(frame);
    Some(())
}

fn read_tag(general: &mut Stream, tracks: &mut [Track], tag: &[u8]) {
    let target = child(tag, 0x63C0).unwrap_or_default();
    let uid = child(target, 0x63C5).map_or(0, number);
    // Tags of chapters and attachments say nothing about the file.
    if child(target, 0x63C4)
        .or(child(target, 0x63C6))
        .map_or(0, number)
        != 0
    {
        return;
    }
    for (_, simple) in elements(tag).filter(|e| e.0 == 0x67C8) {
        let name = child(simple, 0x45A3).map(text).unwrap_or_default();
        let value = child(simple, 0x4487).map(text).unwrap_or_default();
        if uid == 0 {
            // The writing application is known from the header.
            if name != "ENCODER" || !general.has("Encoded_Application") {
                tags::set(general, &name, &value);
            }
            continue;
        }
        let Some(track) = tracks.iter_mut().find(|t| t.uid == uid) else {
            continue;
        };
        let s = &mut track.stream;
        // Older mkvmerge versions add the language: "BPS-eng".
        match name.split_once("-").map_or(name.as_str(), |(n, _)| n) {
            "DURATION" => {
                if let Some(ms) = clock(&value).filter(|ms| *ms > 0.0) {
                    s.set("Duration", format!("{ms:.6}"));
                }
            }
            "BPS" => {
                if value.parse::<u64>().is_ok_and(|rate| rate > 0) {
                    s.set("BitRate", value);
                }
            }
            "NUMBER_OF_FRAMES" if s.kind == Kind::Text => s.set("ElementCount", value),
            "NUMBER_OF_FRAMES" => s.set("FrameCount", value),
            "NUMBER_OF_BYTES" => s.set("StreamSize", value),
            "ENCODER" => s.set("Encoded_Library", value),
            _ => {}
        }
    }
}

/// "00:01:02.500000000" as milliseconds.
fn clock(text: &str) -> Option<f64> {
    let mut seconds = 0.0;
    for part in text.split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(seconds * 1000.0)
}

fn chapters(report: &mut Report, body: &[u8]) {
    for (_, edition) in elements(body).filter(|e| e.0 == 0x45B9) {
        let mut menu = Stream::new(Kind::Menu);
        for (_, atom) in elements(edition).filter(|e| e.0 == 0xB6) {
            let start = child(atom, 0x91).map_or(0, number);
            let names: Vec<String> = elements(atom)
                .filter(|e| e.0 == 0x80)
                .map(|(_, display)| {
                    let name = child(display, 0x85).map(text).unwrap_or_default();
                    let language = child(display, 0x437D).or(child(display, 0x437C));
                    let language = language.map_or("eng".to_owned(), text);
                    match tables::language_code(&language).as_str() {
                        "" => name,
                        code => format!("{code}:{name}"),
                    }
                })
                .collect();
            menu.extra(&format::clock(start as f64 / 1e6), names.join(" - "));
        }
        report.push(menu);
    }
}

fn attachments(report: &mut Report, body: &[u8]) {
    let mut names = Vec::new();
    for (_, file) in elements(body).filter(|e| e.0 == 0x61A7) {
        let name = child(file, 0x466E).map(text).unwrap_or_default();
        let mime = child(file, 0x4660).map(text).unwrap_or_default();
        if mime.starts_with("image/") {
            let picture = child(file, 0x465C).unwrap_or_default();
            let cover = name.to_lowercase().contains("cover");
            let kind = if cover { "Cover" } else { "Picture" };
            tags::cover(report, picture, kind, &mime, "Attachment");
        }
        names.push(name);
    }
    if !names.is_empty() {
        report.general_mut().extra("Attachments", names.join(" / "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_variable_length() {
        assert_eq!(vint(&[0x81], false), Some((1, 1)));
        assert_eq!(vint(&[0x40, 0x02], false), Some((2, 2)));
        assert_eq!(vint(&[0xFF], false), Some((u64::MAX, 1)));
        assert_eq!(
            vint(&[0x1A, 0x45, 0xDF, 0xA3], true),
            Some((0x1A45_DFA3, 4))
        );
        assert_eq!(vint(&[0], false), None);
    }

    #[test]
    fn frame_lengths_become_usual_rates() {
        let rate = |ns| {
            let mut s = Stream::new(Kind::Video);
            frame_rate(&mut s, ns);
            (s.number("FrameRate_Num"), s.number("FrameRate_Den"))
        };
        assert_eq!(rate(40_000_000), (Some(25.0), Some(1.0)));
        assert_eq!(rate(41_708_333), (Some(24_000.0), Some(1001.0)));
        assert_eq!(rate(33_366_667), (Some(30_000.0), Some(1001.0)));
        assert_eq!(rate(16_666_667), (Some(60.0), Some(1.0)));
    }
}
