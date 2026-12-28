//! MPEG program streams: .vob, .mpg and the .sub files of VobSub.

use super::raw;
use super::ts::hex_id;
use crate::bits::{Bits, be16, find};
use crate::codec::{self, Data, start_codes};
use crate::format::whole;
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use std::collections::BTreeMap;

/// Small files are read as a whole, of large ones only the start and the end.
const MAX_WHOLE: u64 = 128 * 1024 * 1024;
const HEAD: u64 = 32 * 1024 * 1024;
const TAIL: u64 = 8 * 1024 * 1024;
const MAX_KEPT: usize = 4 * 1024 * 1024;
const STEP: u64 = 4 * 1024 * 1024;

pub fn recognise(head: &[u8]) -> bool {
    head.starts_with(&[0, 0, 1, 0xBA])
}

#[derive(Default)]
struct Elementary {
    order: usize,
    bytes: u64,
    /// The first data, for the codec parsers.
    kept: Vec<u8>,
    /// The four bytes in front of the samples, which describe PCM.
    head: Vec<u8>,
    first: Option<u64>,
    last: Option<u64>,
    /// Everything from the packet with the last time stamp on.
    ending: Vec<u8>,
    pictures: u64,
    /// The last bytes: a start code can lie across two packets.
    carry: Vec<u8>,
}

#[derive(Default)]
struct State {
    /// By stream number, and the number inside of private streams.
    streams: BTreeMap<(u8, u8), Elementary>,
    navigation: bool,
}

pub fn parse(source: &Source, report: &mut Report) -> Option<()> {
    let len = source.len();
    let mut state = State::default();
    let complete = len <= MAX_WHOLE;
    if complete {
        read(source, 0, len, &mut state, false);
    } else {
        read(source, 0, HEAD, &mut state, false);
        read(source, len - TAIL, len, &mut state, true);
    }
    report.general_mut().set("Format", "MPEG-PS");
    let mut made: Vec<(usize, Stream)> = state
        .streams
        .iter()
        .filter_map(|(id, stream)| Some((stream.order, make_stream(*id, stream, complete)?)))
        .collect();
    made.sort_by_key(|(order, _)| *order);
    let video = made.iter().find(|m| m.1.kind == Kind::Video);
    let video_delay = video.and_then(|m| m.1.number("Delay"));
    for (_, mut s) in made {
        if let (Kind::Audio, Some(video), Some(own)) = (s.kind, video_delay, s.number("Delay")) {
            s.set("Video_Delay", whole(own - video));
        }
        report.push(s);
    }
    if state.navigation {
        let mut menu = Stream::new(Kind::Menu);
        menu.set("Format", "DVD-Video");
        report.push(menu);
    }
    Some(())
}

fn read(source: &Source, start: u64, end: u64, state: &mut State, tail: bool) {
    let mut at = start;
    let mut bytes = Vec::new();
    let mut base = at;
    while at < end {
        // Enough for the longest packet, or the end of the file.
        let place = (at - base) as usize;
        if place + 70_000 > bytes.len() && base + (bytes.len() as u64) < source.len() {
            base = at;
            bytes = source.read(at, STEP);
            if bytes.is_empty() {
                return;
            }
        }
        let rest = bytes.get((at - base) as usize..).unwrap_or_default();
        if rest.len() < 6 {
            return;
        }
        at += match packet(rest, state, tail) {
            Some(len) => len as u64,
            // Damaged, or the middle of a packet: go on at the next start code.
            None => match find(&rest[1..], &[0, 0, 1]) {
                Some(skip) => skip as u64 + 1,
                None => (rest.len() as u64 - 2).max(1),
            },
        };
    }
}

/// Length of the part at the start of `bytes`.
fn packet(bytes: &[u8], state: &mut State, tail: bool) -> Option<usize> {
    if bytes.get(..3)? != [0, 0, 1] {
        return None;
    }
    let id = bytes[3];
    match id {
        0xB9 => return Some(4),
        0xBA => {
            return match bytes.get(4)? >> 6 {
                1 => Some(14 + usize::from(bytes.get(13)? & 7)),
                _ => Some(12),
            };
        }
        0xBB..=0xFF => {}
        _ => return None,
    }
    let len = 6 + usize::from(be16(bytes, 4)?);
    let body = &bytes[6..len.min(bytes.len())];
    match id {
        0xBF => state.navigation |= matches!(body.first(), Some(0 | 1)) && body.len() > 900,
        0xBD | 0xC0..=0xEF | 0xFD => {
            let _ = content(id, body, state, tail);
        }
        _ => {}
    }
    Some(len)
}

fn time(bytes: &[u8]) -> Option<u64> {
    let mut b = Bits::new(bytes.get(..5)?);
    b.skip(4)?;
    let high = b.u64(3)?;
    b.skip(1)?;
    let middle = b.u64(15)?;
    b.skip(1)?;
    Some(high << 30 | middle << 15 | b.u64(15)?)
}

fn content(id: u8, body: &[u8], state: &mut State, tail: bool) -> Option<()> {
    let (stamp, mut data);
    if body.first()? >> 6 == 2 {
        let start = 3 + usize::from(*body.get(2)?);
        stamp = if body[1] & 0x80 != 0 {
            time(body.get(3..)?)
        } else {
            None
        };
        data = body.get(start..)?;
    } else {
        // MPEG-1: filling bytes, a buffer size, and the time stamps.
        let mut rest = body;
        while let [0xFF, more @ ..] = rest {
            rest = more;
        }
        if rest.first()? >> 6 == 1 {
            rest = rest.get(2..)?;
        }
        let (skip, has_time) = match rest.first()? >> 4 {
            2 => (5, true),
            3 => (10, true),
            _ => (1, false),
        };
        stamp = if has_time { time(rest) } else { None };
        data = rest.get(skip..)?;
    }
    let mut inner = 0;
    let mut head = &[][..];
    if id == 0xBD {
        inner = *data.first()?;
        let skip = match inner {
            // AC-3 as in broadcasts, without the DVD header.
            0x0B if data.get(1) == Some(&0x77) => 0,
            0x20..=0x3F => 1,
            0x80..=0x8F | 0xC0..=0xCF => 4,
            0xA0..=0xAF => 7,
            0xB0..=0xBF => 5,
            _ => return None,
        };
        if inner >= 0xA0 && skip == 7 {
            head = data.get(4..7)?;
        }
        data = data.get(skip..)?;
    }
    let order = state.streams.len();
    if tail && !state.streams.contains_key(&(id, inner)) {
        return None;
    }
    let stream = state.streams.entry((id, inner)).or_insert(Elementary {
        order,
        ..Elementary::default()
    });
    if stream.head.is_empty() {
        stream.head = head.to_vec();
    }
    stream.bytes += data.len() as u64;
    if !tail && stream.kept.len() < MAX_KEPT {
        stream.kept.extend(data);
    }
    if let Some(stamp) = stamp {
        let first = *stream.first.get_or_insert(stamp);
        // Pictures are not stored in the order of their display.
        if stamp < first && !tail && first - stamp < 90_000 {
            stream.first = Some(stamp);
        }
        if tail || stream.last.is_none_or(|last| stamp >= last) {
            stream.last = Some(stamp);
            stream.ending.clear();
        }
    }
    if (0xE0..=0xEF).contains(&id) {
        stream.carry.extend(data);
        let marks = stream.carry.windows(4);
        stream.pictures += marks.filter(|w| *w == [0, 0, 1, 0]).count() as u64;
        let keep = stream.carry.len().saturating_sub(3);
        stream.carry.drain(..keep);
    } else if stream.ending.len() < 1 << 20 {
        stream.ending.extend(data);
    }
    Some(())
}

fn format(id: (u8, u8), stream: &Elementary) -> Option<(Kind, &'static str)> {
    Some(match id {
        (0xBD, 0x0B | 0x80..=0x87 | 0xC0..=0xCF) => (Kind::Audio, "AC-3"),
        (0xBD, 0x88..=0x8F) => (Kind::Audio, "DTS"),
        (0xBD, 0xA0..=0xAF) => (Kind::Audio, "PCM"),
        (0xBD, 0xB0..=0xBF) if find(&stream.kept, &[0xF8, 0x72, 0x6F]).is_some() => {
            (Kind::Audio, "TrueHD")
        }
        (0xBD, 0x20..=0x3F) => (Kind::Text, "RLE"),
        (0xC0..=0xDF, _) if codec::aac::adts(&stream.kept).is_some() => (Kind::Audio, "AAC"),
        (0xC0..=0xDF, _) => (Kind::Audio, "MPEG Audio"),
        (0xE0..=0xEF, _) => {
            let units = start_codes(&stream.kept);
            let head = units.iter().any(|u| u[0] == 0xB3);
            let found = || raw::video_format(&units);
            let name = if head { Some("MPEG Video") } else { found() };
            (Kind::Video, name?)
        }
        (0xFD, _) if start_codes(&stream.kept).iter().any(|u| u[0] == 0x0F) => {
            (Kind::Video, "VC-1")
        }
        _ => return None,
    })
}

fn make_stream(id: (u8, u8), stream: &Elementary, complete: bool) -> Option<Stream> {
    let (kind, format) = format(id, stream)?;
    let mut s = Stream::new(kind);
    let (outer, inner) = (u32::from(id.0), u32::from(id.1));
    if id.0 == 0xBD && inner != 0x0B {
        s.set("ID", format!("{outer}-{inner}"));
        s.set("ID/String", format!("{}-{}", hex_id(outer), hex_id(inner)));
        s.set("MuxingMode", "DVD-Video");
    } else {
        s.set("ID", outer);
        s.set("ID/String", hex_id(outer));
    }
    s.set("FirstPacketOrder", stream.order);
    s.set("Format", format);
    if format == "PCM" {
        pcm(&mut s, &stream.head)?;
    }
    let mut data = Data::default();
    data.frames.push(match format {
        "MPEG Audio" => {
            let (skip, _) = codec::mpa::first_frame(&stream.kept)?;
            stream.kept[skip..].to_vec()
        }
        _ => stream.kept.clone(),
    });
    codec::probe(&mut s, &data);

    let span = stream.first.zip(stream.last);
    // The clock can start again in the middle of a disc's film.
    let span = span.filter(|(first, last)| last >= first);
    let mut ms = span.map(|(first, last)| (last - first) as f64 / 90.0);
    match kind {
        Kind::Video => {
            let rate = s.number("FrameRate_Num").zip(s.number("FrameRate_Den"));
            let length = rate.map(|(num, den)| den * 1000.0 / num);
            ms = ms.zip(length).map(|(ms, length)| ms + length);
            if complete && format == "MPEG Video" && stream.pictures > 0 {
                s.set("FrameCount", stream.pictures);
                ms = length.map(|length| length * stream.pictures as f64);
            }
        }
        Kind::Audio if format == "PCM" && complete => {
            let rate = s.number("BitRate")?;
            ms = Some(stream.bytes as f64 * 8000.0 / rate);
        }
        Kind::Audio => {
            let sum = raw::sum(format, &stream.ending);
            ms = ms.map(|ms| ms + sum.ms());
            // A constant rate is more precise than the time stamps.
            if complete && let Some(rate) = s.number("BitRate").filter(|r| *r > 0.0) {
                let samples = s.number("SamplesPerFrame").zip(s.number("SamplingRate"));
                let exact = stream.bytes as f64 * 8000.0 / rate;
                ms = Some(exact);
                if let Some((samples, sampling)) = samples {
                    s.set("FrameCount", whole(exact * sampling / samples / 1000.0));
                }
            }
        }
        _ => {}
    }
    if let Some(ms) = ms.filter(|ms| *ms >= 1.0) {
        s.set("Duration", whole(ms));
    }
    if let Some(first) = stream.first {
        s.set("Delay", format!("{:.6}", first as f64 / 90.0));
        s.set("Delay_Source", "Container");
    }
    if complete {
        s.set("StreamSize", stream.bytes);
    }
    Some(s)
}

/// The DVD header: sample size, sampling rate and channels.
fn pcm(s: &mut Stream, head: &[u8]) -> Option<()> {
    let mut b = Bits::new(head.get(1..)?);
    let depth = *[16u32, 20, 24].get(b.u(2)? as usize)?;
    let rate = [48_000, 96_000, 44_100, 32_000][b.u(2)? as usize];
    b.skip(1)?;
    let channels = b.u(3)? + 1;
    s.set("Format_Settings_Endianness", "Big");
    s.set("Format_Settings_Sign", "Signed");
    s.set("BitRate_Mode", "CBR");
    s.set("BitDepth", depth);
    s.set("SamplingRate", rate);
    s.set("Channel(s)", channels);
    s.set("BitRate", depth * rate * channels);
    Some(())
}
