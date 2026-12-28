//! Lossless audio files: Monkey's Audio, WavPack, and the DSD files made of SACDs.

use crate::bits::{be, be16, be32, le, le16, le32, text};
use crate::codec::default_layout;
use crate::format::whole;
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use crate::tags;

/// Length from the number of samples, and the bit rate from the size.
fn finish(s: &mut Stream, samples: u64, rate: u64, size: u64) {
    s.set("Compression_Mode", "Lossless");
    s.set("StreamSize", size);
    if rate == 0 {
        return;
    }
    s.set("SamplingRate", rate);
    if samples > 0 {
        s.set("SamplingCount", samples);
        s.set("Duration", whole(samples as f64 * 1000.0 / rate as f64));
    }
}

pub fn ape(source: &Source, report: &mut Report, start: u64) -> Option<()> {
    let general = report.general_mut();
    general.set("Format", "Monkey's Audio");
    let end = tags::at_end(source, report).max(start);
    let head = source.read(start, 256);
    let version = le16(&head, 4)?;
    let mut s = Stream::new(Kind::Audio);
    s.set("Format", "Monkey's Audio");
    let number = format!("{:.3}", f64::from(version) / 1000.0);
    report.general_mut().set("Format_Version", &number);
    s.set("Format_Version", number);

    let (level, per_frame, last, frames, depth, channels, rate);
    if version >= 3980 {
        let at = le32(&head, 8)? as usize;
        let head = source.read(start + at as u64, 24);
        level = le16(&head, 0)?;
        per_frame = le32(&head, 4)?;
        last = le32(&head, 8)?;
        frames = le32(&head, 12)?;
        depth = le16(&head, 16)?;
        channels = le16(&head, 18)?;
        rate = le32(&head, 20)?;
    } else {
        level = le16(&head, 6)?;
        let flags = le16(&head, 8)?;
        depth = match flags {
            _ if flags & 1 != 0 => 8,
            _ if flags & 8 != 0 => 24,
            _ => 16,
        };
        channels = le16(&head, 10)?;
        rate = le32(&head, 12)?;
        frames = le32(&head, 24)?;
        last = le32(&head, 28)?;
        per_frame = match version {
            3950.. => 73_728 * 4,
            3900.. => 73_728,
            3800.. if level == 4000 => 73_728,
            _ => 9216,
        };
    }
    let samples = u64::from(frames.saturating_sub(1)) * u64::from(per_frame) + u64::from(last);
    s.set("Channel(s)", channels);
    s.set("BitDepth", depth);
    let level = match level {
        1000 => "Fast",
        2000 => "Normal",
        3000 => "High",
        4000 => "Extra-high",
        5000 => "Insane",
        _ => "",
    };
    s.set("Encoded_Library_Settings", level);
    finish(&mut s, samples, rate.into(), end - start);
    report.push(s);
    tags::title_is_track(report.general_mut());
    Some(())
}

pub fn wavpack(source: &Source, report: &mut Report, start: u64) -> Option<()> {
    const RATES: [u32; 15] = [
        6000, 8000, 9600, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 64_000,
        88_200, 96_000, 192_000,
    ];
    report.general_mut().set("Format", "WavPack");
    let end = tags::at_end(source, report).max(start);
    let mut s = Stream::new(Kind::Audio);
    s.set("Format", "WavPack");
    s.set("BitRate_Mode", "VBR");
    let (mut at, mut samples, mut rate, mut channels) = (start, 0, 0u64, 0u32);
    let (mut lossy, mut told) = (false, None);
    // Sound with more than two channels takes several blocks in a row.
    for block in 0..16 {
        let head = source.exact(at, 32)?;
        if !head.starts_with(b"wvpk") {
            break;
        }
        let size = le32(&head, 4)?;
        let flags = le32(&head, 24)?;
        let body = source.read(at + 32, u64::from(size).saturating_sub(24).min(1 << 20));
        channels += if flags & 4 != 0 { 1 } else { 2 };
        if block == 0 {
            let version = le16(&head, 8)?;
            s.set(
                "Format_Profile",
                format!("{}.{:02}", version >> 8, version & 0xFF),
            );
            samples = match le32(&head, 12)? {
                u32::MAX => 0,
                low => u64::from(head[11]) << 32 | u64::from(low),
            };
            rate = RATES
                .get((flags >> 23 & 15) as usize)
                .map_or(0, |&r| r.into());
            lossy = flags & 8 != 0;
            let depth = ((flags & 3) + 1) * 8 - (flags >> 13 & 31).min(7);
            if flags & 1 << 31 == 0 {
                s.set("BitDepth", depth);
            }
        }
        for (id, part) in wavpack_parts(&body) {
            match id {
                0x27 => rate = le(part, 0, part.len().min(4))?,
                0x0D => told = part.first().map(|&count| u32::from(count)),
                0x25 => settings(&mut s, part),
                0x0E if block == 0 => {
                    s.set("Format_Settings_Mode", "DSD");
                    // Stored as bytes of eight samples each.
                    let factor = 8u64 << (part.first()? & 31).min(8);
                    samples *= 8;
                    rate *= factor;
                    if factor > 8 {
                        samples = samples / 8 * factor;
                    }
                }
                _ => {}
            }
        }
        if flags & 1 << 12 != 0 {
            break;
        }
        at += 8 + u64::from(size);
    }
    let channels = told.unwrap_or(channels);
    s.set("Channel(s)", channels);
    if channels > 2 {
        default_layout(&mut s, channels);
    }
    finish(&mut s, samples, rate, end - start);
    if lossy {
        s.set("Compression_Mode", "Lossy");
    }
    report.push(s);
    tags::title_is_track(report.general_mut());
    Some(())
}

/// The parts of a block: number and content.
fn wavpack_parts(mut bytes: &[u8]) -> Vec<(u8, &[u8])> {
    let mut parts = Vec::new();
    while let [id, rest @ ..] = bytes {
        let wide = if id & 0x80 != 0 { 3 } else { 1 };
        let Some(len) = le(rest, 0, wide) else { break };
        let len = len as usize * 2;
        let Some(body) = rest.get(wide..wide + len) else {
            break;
        };
        // Sizes count pairs of bytes; a flag marks an unused last one.
        let used = len.saturating_sub(usize::from(id & 0x40 != 0));
        parts.push((id & 0x3F, &body[..used]));
        bytes = &rest[wide + len..];
    }
    parts
}

/// The options that the encoder was started with.
fn settings(s: &mut Stream, part: &[u8]) {
    let flags = le(part, 0, part.len().min(3)).unwrap_or(0) << 8;
    let mut options = Vec::new();
    for (bit, name) in [(0x200, "-f"), (0x800, "-h"), (0x1000, "-hh")] {
        if flags & bit != 0 {
            options.push(name.to_owned());
        }
    }
    if flags & 0x200_0000 != 0 {
        let level = part.get(3).map(u8::to_string);
        options.push(format!("-x{}", level.unwrap_or_default()));
    }
    s.set("Encoded_Library_Settings", options.join(" "));
}

/// "DSD64" has 64 times the sampling rate of a CD, or of 48 kHz.
pub(super) fn dsd_name(rate: u64) -> String {
    let base = if rate.is_multiple_of(44_100) {
        44_100
    } else {
        48_000
    };
    format!("DSD{}", rate / base)
}

pub fn dsf(source: &Source, report: &mut Report) -> Option<()> {
    let head = source.exact(0, 80)?;
    let general = report.general_mut();
    general.set("Format", "DSF");
    general.set("Format_Version", le32(&head, 40)?);
    let (channels, rate) = (le32(&head, 52)?, le32(&head, 56)?);
    let samples = le(&head, 64, 8)?;
    let mut s = Stream::new(Kind::Audio);
    s.set("Format", "DSD");
    s.set("Format_Commercial_IfAny", dsd_name(rate.into()));
    let little = le32(&head, 60)? == 1;
    let order = if little { "Little" } else { "Big" };
    s.set("Format_Settings_Endianness", order);
    s.set("Channel(s)", channels);
    default_layout(&mut s, channels);
    s.set("BitRate", u64::from(rate) * u64::from(channels));
    let data = 28 + le(&head, 32, 8)?;
    let size = source.exact(data, 12).and_then(|head| le(&head, 4, 8));
    let size = size.map_or(0, |size| size.saturating_sub(12).min(source.len()));
    finish(&mut s, samples, rate.into(), size);
    report.push(s);
    let tag = le(&head, 20, 8)?;
    if tag > 0 {
        let _ = tags::id3v2(report, &source.read(tag, 16 << 20));
        tags::title_is_track(report.general_mut());
    }
    Some(())
}

pub fn dff(source: &Source, report: &mut Report) -> Option<()> {
    report.general_mut().set("Format", "DSDIFF");
    let mut s = Stream::new(Kind::Audio);
    s.set("Format", "DSD");
    let (mut rate, mut channels, mut samples, mut size) = (0u64, 0u32, 0, 0);
    let mut at = 16;
    while let Some(head) = source.exact(at, 12) {
        let len = be(&head, 4, 8)?;
        let start = at + 12;
        match &head[..4] {
            b"FVER" => {
                let version: Vec<String> =
                    source.read(start, 4).iter().map(u8::to_string).collect();
                report
                    .general_mut()
                    .set("Format_Version", version.join("."));
            }
            b"PROP" => {
                let body = source.read(start, len.min(1 << 16));
                let mut at = 4;
                while let Some(len) = be(&body, at + 4, 8) {
                    let part = body.get(at + 12..).unwrap_or_default();
                    match &body[at..at + 4] {
                        b"FS  " => rate = be32(part, 0)?.into(),
                        b"CHNL" => channels = be16(part, 0)?.into(),
                        b"CMPR" if part.starts_with(b"DST ") => s.set("Format", "DST"),
                        _ => {}
                    }
                    at = at.checked_add(12)?.checked_add(len as usize)?;
                    at += at % 2;
                }
            }
            b"DSD " => {
                size = len.min(source.len() - start);
                samples = size * 8 / u64::from(channels.max(1));
                s.set("BitRate", rate * u64::from(channels));
            }
            b"DST " => {
                size = len.min(source.len() - start);
                // The first part inside says how many frames follow, and their rate.
                let info = source.exact(start, 18)?;
                let (count, per_second) = (be32(&info, 12)?, be16(&info, 16)?);
                if info.starts_with(b"FRTE") && per_second > 0 {
                    samples = u64::from(count) * rate / u64::from(per_second);
                    s.set("FrameCount", count);
                    s.set("SamplesPerFrame", rate / u64::from(per_second));
                }
            }
            b"ID3 " => {
                let _ = tags::id3v2(report, &source.read(start, len.min(16 << 20)));
            }
            b"DIIN" => {
                let body = source.read(start, len.min(1 << 16));
                let mut at = 0;
                while let Some(len) = be(&body, at + 4, 8) {
                    let part = body.get(at + 12..).unwrap_or_default();
                    let name = match &body[at..at + 4] {
                        b"DIAR" => "ARTIST",
                        b"DITI" => "TITLE",
                        _ => "",
                    };
                    if !name.is_empty() {
                        let len = be32(part, 0)? as usize;
                        let value = part.get(4..4usize.checked_add(len)?)?;
                        tags::set(report.general_mut(), name, &text(value));
                    }
                    at = at.checked_add(12)?.checked_add(len as usize)?;
                    at += at % 2;
                }
            }
            _ => {}
        }
        at = start.checked_add(len)?.checked_add(len % 2)?;
    }
    if rate > 0 {
        s.set("Format_Commercial_IfAny", dsd_name(rate));
    }
    s.set("Channel(s)", channels);
    default_layout(&mut s, channels);
    finish(&mut s, samples, rate, size);
    report.push(s);
    tags::title_is_track(report.general_mut());
    Some(())
}
