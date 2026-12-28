//! Flash Video.

use crate::bits::{be, be16, be32};
use crate::codec::{self, Data};
use crate::format::whole;
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use crate::tags;

/// Of larger files only the start is walked through, and the last tag.
const MAX_SCAN: u64 = 64 * 1024 * 1024;
const WANTED: usize = 8;

#[derive(Default)]
struct Track {
    /// The first byte, which names the codec.
    code: Option<u8>,
    /// Newer files have four letters instead.
    name: String,
    data: Data,
    count: u64,
    bytes: u64,
    first: u32,
    last: u32,
}

pub fn parse(source: &Source, report: &mut Report) -> Option<()> {
    report.general_mut().set("Format", "Flash Video");
    let start = u64::from(be32(&source.exact(5, 4)?, 0)?);
    let mut at = start.saturating_add(4);
    let mut tracks = [Track::default(), Track::default()];
    let mut values = Vec::new();
    let end = source.len();
    let complete = end <= MAX_SCAN;
    while at < end.min(MAX_SCAN) {
        let Some(head) = source.exact(at, 11) else {
            break;
        };
        let size = be(&head, 1, 3)?;
        let time = (be(&head, 4, 3)? | be(&head, 7, 1)? << 24) as u32;
        let place = at + 11;
        match head[0] & 0x1F {
            8 => audio_tag(&mut tracks[1], &source.read(place, size), time),
            9 => video_tag(&mut tracks[0], &source.read(place, size), time),
            18 if values.is_empty() => {
                let _ = script(&source.read(place, size), &mut values);
            }
            10..=18 => {}
            _ => break,
        }
        at = place + size + 4;
    }
    let number = |name: &str| {
        let found = values.iter().find(|v: &&(String, Value)| v.0 == name);
        match found {
            Some((_, Value::Number(n))) if *n > 0.0 && n.is_finite() => Some(*n),
            _ => None,
        }
    };
    let mut length = number("duration").map(|seconds| seconds * 1000.0);
    if !complete {
        length = length.or_else(|| last_time(source));
    }
    let general = report.general_mut();
    if let Some(ms) = length {
        general.set("Duration", whole(ms));
    }
    for (name, value) in &values {
        let Value::Text(value) = value else { continue };
        match name.as_str() {
            "encoder" => general.set("Encoded_Application", value),
            "metadatacreator" => general.set("Tagged_Application", value),
            "creationdate" => general.set("Encoded_Date", value),
            "title" | "artist" | "album" | "date" | "genre" | "comment" | "description"
            | "copyright" => tags::set(general, name, value),
            _ => {}
        }
    }

    let [video, audio] = tracks;
    if let Some(mut s) = video_stream(&video) {
        if let (Some(width), Some(height)) = (number("width"), number("height")) {
            s.set("Width", width);
            s.set("Height", height);
        }
        codec::probe(&mut s, &video.data);
        let rate = number("framerate").filter(|r| *r <= 1000.0);
        let span = f64::from(video.last.saturating_sub(video.first));
        if complete {
            s.set("FrameCount", video.count);
        }
        if video.count > 10 && span > 0.0 {
            // Whole milliseconds: only good enough over many frames.
            let measured = (video.count - 1) as f64 * 1000.0 / span;
            let near = rate.filter(|r| (r - measured).abs() / r < 0.02);
            if !s.has("FrameRate_Num") {
                super::ts::set_measured_rate(&mut s, near.unwrap_or(measured));
            }
        } else if let Some(rate) = rate {
            super::ts::set_measured_rate(&mut s, rate);
        }
        finish(&mut s, &video, length, complete);
        report.push(s);
    }
    if let Some(mut s) = audio_stream(&audio) {
        codec::probe(&mut s, &audio.data);
        finish(&mut s, &audio, length, complete);
        if video.count > 0 {
            let delay = i64::from(audio.first) - i64::from(video.first);
            s.set("Video_Delay", delay);
        }
        report.push(s);
    }
    Some(())
}

/// The size of the last tag comes after it.
fn last_time(source: &Source) -> Option<f64> {
    let end = source.len();
    let size = u64::from(be32(&source.exact(end - 4, 4)?, 0)?);
    let head = source.exact(end.checked_sub(size + 4)?, 11)?;
    Some((be(&head, 4, 3)? | be(&head, 7, 1)? << 24) as f64)
}

fn finish(s: &mut Stream, track: &Track, length: Option<f64>, complete: bool) {
    if complete {
        s.set("StreamSize", track.bytes);
        let mut ms = f64::from(track.last.saturating_sub(track.first));
        let frame = s
            .number("FrameRate_Den")
            .zip(s.number("FrameRate_Num"))
            .or(s.number("SamplesPerFrame").zip(s.number("SamplingRate")));
        ms += frame.map_or(0.0, |(part, rate)| part * 1000.0 / rate);
        if ms >= 1.0 {
            s.set("Duration", whole(ms));
        }
    } else if let Some(ms) = length {
        s.set("Duration", whole(ms));
    }
    s.set("Delay", track.first);
    s.set("Delay_Source", "Container");
}

fn add(track: &mut Track, body: &[u8], time: u32) {
    if track.count == 0 {
        track.first = time;
    }
    track.last = track.last.max(time);
    track.count += 1;
    track.bytes += body.len() as u64;
    if track.data.frames.len() < WANTED {
        track.data.frames.push(body.to_vec());
    }
}

fn video_tag(track: &mut Track, body: &[u8], time: u32) {
    let Some(&code) = body.first() else { return };
    if code & 0x80 != 0 {
        let Some(name) = body.get(1..5) else { return };
        track.name = crate::bits::latin1(name);
        track.code = Some(code);
        let rest = &body[5..];
        match code & 15 {
            0 => track.data.config = rest.to_vec(),
            // The time of display differs from that of decoding.
            1 if name != b"av01" && name != b"vp09" => {
                add(track, rest.get(3..).unwrap_or_default(), time);
            }
            1 | 3 => add(track, rest, time),
            _ => {}
        }
        return;
    }
    // Commands for the player.
    if code >> 4 == 5 {
        return;
    }
    track.code = Some(code & 15);
    if [7, 12].contains(&(code & 15)) {
        let rest = body.get(5..).unwrap_or_default();
        match body.get(1) {
            Some(0) => track.data.config = rest.to_vec(),
            Some(1) => add(track, rest, time),
            _ => {}
        }
        return;
    }
    add(track, &body[1..], time);
}

fn audio_tag(track: &mut Track, body: &[u8], time: u32) {
    let Some((&code, rest)) = body.split_first() else {
        return;
    };
    track.code = Some(code);
    match (code >> 4, rest) {
        (10, [0, config @ ..]) => track.data.config = config.to_vec(),
        (10, [_, frame @ ..]) => add(track, frame, time),
        _ => add(track, rest, time),
    }
}

fn video_stream(track: &Track) -> Option<Stream> {
    let code = track.code?;
    let mut s = Stream::new(Kind::Video);
    let format = match (track.name.as_str(), code) {
        ("avc1", _) => "AVC",
        ("hvc1", _) => "HEVC",
        ("av01", _) => "AV1",
        ("vp09", _) => "VP9",
        ("", 2) => "Sorenson Spark",
        ("", 3) => "Screen video",
        ("", 4 | 5) => "VP6",
        ("", 6) => "Screen video 2",
        ("", 7) => "AVC",
        ("", 12) => "HEVC",
        _ => return None,
    };
    s.set("Format", format);
    if track.name.is_empty() {
        s.set("CodecID", code);
    } else {
        s.set("CodecID", &track.name);
    }
    if code <= 6 {
        s.set("BitDepth", 8);
    }
    Some(s)
}

fn audio_stream(track: &Track) -> Option<Stream> {
    let code = track.code?;
    let mut s = Stream::new(Kind::Audio);
    let format = match code >> 4 {
        0 | 3 => "PCM",
        1 => "ADPCM",
        2 | 14 => "MPEG Audio",
        4..=6 => "Nellymoser",
        7 | 8 => "G.711",
        10 => "AAC",
        11 => "Speex",
        _ => return None,
    };
    s.set("Format", format);
    s.set("CodecID", code >> 4);
    if format == "AAC" {
        let object = track.data.config.first().map_or(2, |b| b >> 3);
        s.set("CodecID", format!("10-{object}"));
        return Some(s);
    }
    let rate = match code >> 4 {
        4 | 11 => 16_000,
        5 | 7 | 8 | 14 => 8000,
        _ => [5512, 11_025, 22_050, 44_100][usize::from(code >> 2 & 3)],
    };
    s.set("SamplingRate", rate);
    s.set("Channel(s)", (code & 1) + 1);
    if format == "PCM" {
        s.set("BitDepth", if code & 2 != 0 { 16 } else { 8 });
    }
    Some(s)
}

enum Value {
    Number(f64),
    Text(String),
    Other,
}

/// The first script tag: a name and a list of values.
fn script(body: &[u8], values: &mut Vec<(String, Value)>) -> Option<()> {
    let mut at = 0;
    match value(body, &mut at, 0)? {
        (Value::Text(name), _) if name == "onMetaData" => {}
        _ => return None,
    }
    let kind = *body.get(at)?;
    at += match kind {
        8 => 5,
        3 => 1,
        _ => return None,
    };
    list(body, &mut at, 0, values)
}

fn list(
    body: &[u8],
    at: &mut usize,
    depth: usize,
    values: &mut Vec<(String, Value)>,
) -> Option<()> {
    loop {
        let len = usize::from(be16(body, *at)?);
        let name = body.get(*at + 2..*at + 2 + len)?;
        *at += 2 + len;
        if len == 0 && body.get(*at) == Some(&9) {
            *at += 1;
            return Some(());
        }
        let (found, inner) = value(body, at, depth)?;
        values.push((String::from_utf8_lossy(name).into_owned(), found));
        // Values inside of others count too, but the outer ones come first.
        values.extend(inner);
    }
}

fn value(body: &[u8], at: &mut usize, depth: usize) -> Option<(Value, Vec<(String, Value)>)> {
    let kind = *body.get(*at)?;
    *at += 1;
    let mut inner = Vec::new();
    let mut take = |len: usize| {
        let part = body.get(*at..at.checked_add(len)?)?;
        *at += len;
        Some(part)
    };
    let found = match kind {
        0 => Value::Number(f64::from_bits(be(take(8)?, 0, 8)?)),
        1 => {
            take(1)?;
            Value::Other
        }
        2 | 12 => {
            let len = if kind == 2 { 2 } else { 4 };
            let len = be(take(len)?, 0, len)? as usize;
            let text = String::from_utf8_lossy(take(len)?).into_owned();
            Value::Text(text)
        }
        5 | 6 => Value::Other,
        11 => {
            take(10)?;
            Value::Other
        }
        3 | 8 | 10 if depth < 8 => {
            let count = if kind == 3 { 0 } else { be32(take(4)?, 0)? };
            if kind == 10 {
                for _ in 0..count {
                    value(body, at, depth + 1)?;
                }
            } else {
                list(body, at, depth + 1, &mut inner)?;
            }
            Value::Other
        }
        _ => return None,
    };
    Some((found, inner))
}
