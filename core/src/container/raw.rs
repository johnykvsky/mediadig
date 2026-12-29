//! Files without a container: MP3, AAC, AC-3, TrueHD, DTS, VC-1, FLAC, H.264, H.265 and MPEG video.

use crate::codec::{self, Data, aac, ac3, dts, mlp, mpa, start_codes, unescape};
use crate::format::whole;
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use crate::tags;

/// Files up to this size are read as a whole to count their frames.
const MAX_COUNT: u64 = 256 * 1024 * 1024;

/// Sum over the frames in a piece of audio.
#[derive(Default)]
pub struct Sum {
    pub frames: u64,
    pub samples: u64,
    pub rate: u32,
    pub bytes: u64,
}

impl Sum {
    pub fn ms(&self) -> f64 {
        self.samples as f64 * 1000.0 / f64::from(self.rate.max(1))
    }
}

/// Length, samples and sampling rate of the frame at the start.
fn frame(format: &str, bytes: &[u8]) -> Option<(usize, u32, u32)> {
    match format {
        "AAC" => aac::adts(bytes).map(|h| (h.len, 1024, h.rate)),
        "AC-3" | "E-AC-3" => ac3::parse(bytes).map(|h| {
            let samples = if h.dependent { 0 } else { h.samples };
            (h.len, samples, h.rate)
        }),
        "DTS" => dts::parse(bytes).map(|h| (h.len, h.samples, h.rate)),
        "MPEG Audio" => mpa::Header::parse(bytes).map(|h| (h.len, h.samples(), h.rate)),
        _ => None,
    }
}

pub fn sum(format: &str, bytes: &[u8]) -> Sum {
    let mut sum = Sum::default();
    let mut at = 0;
    while at + 4 <= bytes.len() {
        let Some((len, samples, rate)) = frame(format, &bytes[at..]).filter(|f| f.0 > 0) else {
            // DTS-HD puts extensions between the frames, and broken files have gaps.
            at += 1;
            continue;
        };
        sum.frames += 1;
        sum.samples += u64::from(samples);
        sum.rate = rate;
        sum.bytes += len as u64;
        at += len;
    }
    sum
}

pub fn parse(source: &Source, report: &mut Report, start: u64) -> Option<()> {
    if start > 0 {
        let tag = source.read(0, start);
        let _ = tags::id3v2(report, &tag);
    }
    let head = source.read(start, 256 * 1024);
    if head.starts_with(b"fLaC") {
        return super::ogg::flac_file(source, report, start);
    }
    if head.starts_with(b"MAC ") {
        return super::lossless::ape(source, report, start);
    }
    if head.starts_with(b"wvpk") {
        return super::lossless::wavpack(source, report, start);
    }
    if mlp::recognise(&head) {
        return true_hd(source, report, start);
    }
    if head.starts_with(&[0, 0, 1]) || head.starts_with(&[0, 0, 0, 1]) {
        return video(source, report);
    }
    // Two frames in a row, or one that is the whole file.
    let is = |format| {
        let Some((len, ..)) = frame(format, &head) else {
            return false;
        };
        let rest = head.get(len..).unwrap_or_default();
        rest.is_empty() || frame(format, rest).is_some() || format == "DTS"
    };
    if let Some(format) = ["AC-3", "DTS", "AAC"].into_iter().find(|f| is(f)) {
        return audio(source, report, format, start);
    }
    if foreign(&head) {
        return None;
    }
    mp3(source, report, start, &head)
}

/// Programs, archives and documents. MP3 is searched for behind other bytes, and large files
/// of these kinds can have something like it inside.
fn foreign(head: &[u8]) -> bool {
    const STARTS: [&[u8]; 10] = [
        b"MZ",
        b"\x7FELF",
        b"PK\x03\x04",
        b"7z\xBC\xAF\x27\x1C",
        b"Rar!\x1A\x07",
        b"\x1F\x8B\x08",
        b"\xFD7zXZ\0",
        b"\x28\xB5\x2F\xFD",
        b"BZh",
        b"%PDF-",
    ];
    STARTS.iter().any(|start| head.starts_with(start))
}

fn audio(source: &Source, report: &mut Report, format: &str, start: u64) -> Option<()> {
    let mut s = Stream::new(Kind::Audio);
    s.set("Format", format);
    let size = source.len() - start;
    let frames = vec![source.read(start, 64 * 1024)];
    let config = Vec::new();
    codec::probe(&mut s, &Data { config, frames });
    s.set("StreamSize", size);
    if format == "AAC" {
        s.set("BitRate_Mode", "VBR");
    }
    // A constant bit rate already tells the length.
    if !s.has("BitRate") && size <= MAX_COUNT {
        let sum = sum(format, &source.read(start, size));
        s.set("FrameCount", sum.frames);
        s.set("SamplingCount", sum.samples);
        s.set("Duration", whole(sum.ms()));
    }
    let format = match format {
        "AAC" => "ADTS".to_owned(),
        _ => s.get("Format").unwrap_or_default().to_owned(),
    };
    let general = report.general_mut();
    general.set("Format", format);
    let commercial = s.get("Format_Commercial_IfAny").unwrap_or_default();
    general.set("Format_Commercial_IfAny", commercial);
    for name in ["Format_Profile", "Format_AdditionalFeatures"] {
        if general.is("Format", "AC-3") || general.is("Format", "E-AC-3") {
            general.set(name, s.get(name).unwrap_or_default());
        }
    }
    if let (Some(rate), Some(samples)) = (s.number("BitRate"), s.number("SamplesPerFrame"))
        && rate > 0.0
        && let Some(sampling) = s.number("SamplingRate")
    {
        let ms = size as f64 * 8000.0 / rate;
        s.set("Duration", whole(ms));
        s.set("FrameCount", whole(ms * sampling / samples / 1000.0));
    }
    report.push(s);
    Some(())
}

/// The frames have different sizes, so that only counting gives the duration.
fn true_hd(source: &Source, report: &mut Report, start: u64) -> Option<()> {
    let mut s = Stream::new(Kind::Audio);
    s.set("Format", "TrueHD");
    let size = source.len() - start;
    let data = Data {
        config: Vec::new(),
        frames: vec![source.read(start, 64 * 1024)],
    };
    codec::probe(&mut s, &data);
    s.set("StreamSize", size);
    if size <= MAX_COUNT {
        let count = mlp::count(&source.read(start, size));
        s.set("FrameCount", count);
        if let Some((samples, rate)) = s.number("SamplesPerFrame").zip(s.number("SamplingRate")) {
            s.set("Duration", whole(count as f64 * samples * 1000.0 / rate));
        }
    }
    let general = report.general_mut();
    general.set("Format", s.get("Format").unwrap_or_default());
    let commercial = s.get("Format_Commercial_IfAny").unwrap_or_default();
    general.set("Format_Commercial_IfAny", commercial);
    let features = s.get("Format_AdditionalFeatures").unwrap_or_default();
    general.set("Format_AdditionalFeatures", features);
    report.push(s);
    Some(())
}

fn mp3(source: &Source, report: &mut Report, start: u64, head: &[u8]) -> Option<()> {
    let (skipped, header) = mpa::find_start(head, 64 * 1024)?;
    let start = start + skipped as u64;
    let end = tags::at_end(source, report).max(start);
    let general = report.general_mut();
    general.set("Format", "MPEG Audio");
    tags::title_is_track(general);

    let first = &head[skipped..];
    let info = mpa::info(first, &header);
    let mut s = Stream::new(Kind::Audio);
    s.set("Format", "MPEG Audio");
    let audio = first.get(header.len..).and_then(mpa::Header::parse);
    // The frame with the information is not music and can differ from the rest.
    let shown = audio.filter(|_| info.is_some()).unwrap_or(header);
    let (rate, samples) = (f64::from(header.rate), f64::from(header.samples()));
    let mut size = end - start;
    match &info {
        Some(info) => {
            size = size.saturating_sub(header.len as u64);
            s.set("Encoded_Library", &info.library);
            general.set("Encoded_Library", &info.library);
            let frames = info.frames.unwrap_or(0);
            if frames > 0 {
                let whole_ms = f64::from(frames) * samples * 1000.0 / rate;
                let cut = f64::from(info.delay + info.padding) * 1000.0 / rate;
                s.set("Duration", whole((whole_ms - cut).max(0.0)));
                if cut >= 1.0 {
                    s.set("Source_Duration", whole(whole_ms));
                }
                let played = (whole_ms - cut) * rate / 1000.0 / samples;
                s.set("FrameCount", played.ceil());
            }
            if info.vbr {
                s.set("BitRate_Mode", "VBR");
                if let Some(ms) = s.number("Source_Duration").or(s.number("Duration")) {
                    s.set("BitRate", whole(size as f64 * 8000.0 / ms));
                }
            }
        }
        None if size <= MAX_COUNT => {
            // Without information only counting tells whether the rate changes.
            let bytes = source.read(start, size);
            let mut at = 0;
            let mut same = true;
            while let Some(h) = bytes.get(at..).and_then(mpa::Header::parse) {
                same &= h.bit_rate == header.bit_rate;
                at += h.len;
            }
            if !same {
                let sum = sum("MPEG Audio", &bytes);
                s.set("BitRate_Mode", "VBR");
                s.set("BitRate", whole(sum.bytes as f64 * 8000.0 / sum.ms()));
                s.set("FrameCount", sum.frames);
                s.set("Duration", whole(sum.ms()));
            }
        }
        None => {}
    }
    mpa::fill(&mut s, &shown);
    s.set("StreamSize", size);
    if s.is("BitRate_Mode", "CBR") {
        let ms = size as f64 * 8000.0 / f64::from(shown.bit_rate);
        s.set_new("Duration", whole(ms));
        s.set_new("FrameCount", whole(ms * rate / samples / 1000.0));
    }
    report.push(s);
    Some(())
}

/// Which video format the units belong to.
pub(super) fn video_format(units: &[&[u8]]) -> Option<&'static str> {
    let first = units.first()?.first()?;
    if *first == 0xB3 {
        return Some("MPEG Video");
    }
    if [0xB0, 0xB5].contains(first) || *first < 0x20 && units.get(1)?.first()? >> 4 == 2 {
        return Some("MPEG-4 Visual");
    }
    if *first == 0x0F && units.iter().any(|u| u[0] == 0x0E) {
        return Some("VC-1");
    }
    let hevc = |unit: &&[u8]| unit.len() > 2 && [32, 33, 34].contains(&(unit[0] >> 1 & 63));
    let avc = |unit: &&[u8]| unit.len() > 2 && [7, 8].contains(&(unit[0] & 31));
    if units.iter().filter(|u| hevc(u) && u[1] == 1).count() >= 3 {
        return Some("HEVC");
    }
    (units.iter().filter(|u| avc(u)).count() >= 2).then_some("AVC")
}

fn video(source: &Source, report: &mut Report) -> Option<()> {
    let head = source.read(0, 4 << 20);
    let format = video_format(&start_codes(&head))?;
    let mut s = Stream::new(Kind::Video);
    s.set("Format", format);
    let data = Data {
        config: Vec::new(),
        frames: vec![head],
    };
    codec::probe(&mut s, &data);
    s.set("StreamSize", source.len());
    if source.len() <= MAX_COUNT {
        let bytes = source.read(0, source.len());
        s.set("FrameCount", pictures(format, &start_codes(&bytes)));
    }
    let general = report.general_mut();
    general.set("Format", format);
    for name in [
        "Encoded_Library",
        "Encoded_Library_Name",
        "Encoded_Library_Version",
        "Encoded_Library_Settings",
    ] {
        if let Some(field) = crate::tables::field(Kind::General, name) {
            general.set(field.name, s.get(name).unwrap_or_default());
        }
    }
    report.push(s);
    Some(())
}

/// Counts the units that start a picture.
pub fn pictures(format: &str, units: &[&[u8]]) -> usize {
    let starts = |unit: &&&[u8]| {
        let start = unescape(&unit[..unit.len().min(4)]);
        let at = |i: usize| start.get(i).copied().unwrap_or(0);
        match format {
            "AVC" => [1, 5].contains(&(at(0) & 31)) && at(1) & 0x80 != 0,
            "HEVC" => at(0) >> 1 & 63 < 32 && at(2) & 0x80 != 0,
            "MPEG Video" => at(0) == 0,
            "MPEG-4 Visual" => at(0) == 0xB6,
            "VC-1" => at(0) == 0x0D,
            _ => false,
        }
    };
    units.iter().filter(starts).count()
}
