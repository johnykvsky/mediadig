//! Details from the coded data itself. Containers hand over the setup data of a track and
//! its first frames; what the container already said is not overwritten.

pub mod aac;
pub mod ac3;
pub mod av1;
pub mod avc;
pub mod color;
pub mod dts;
pub mod flac;
pub mod hevc;
pub mod mlp;
pub mod mpa;
pub mod mpeg4v;
pub mod mpegv;
pub mod vc1;
pub mod vpx;
pub mod xiph;

use crate::model::{Kind, Stream};

/// What is known of one track.
#[derive(Default)]
pub struct Data {
    /// `avcC`, `hvcC`, the CodecPrivate of Matroska and so on.
    pub config: Vec<u8>,
    pub frames: Vec<Vec<u8>>,
}

/// Fills the fields that the format allows. Broken data leaves them empty.
pub fn probe(s: &mut Stream, data: &Data) {
    let format = s.get("Format").unwrap_or_default().to_owned();
    let first = data.frames.first().map_or(&[][..], Vec::as_slice);
    // Each parser stops at the first thing that makes no sense.
    // The kind is checked too: a broken file can call AAC a video.
    let _ = match (s.kind, format.as_str()) {
        (Kind::Video, "AVC") => avc::probe(s, data),
        (Kind::Video, "HEVC") => hevc::probe(s, data),
        (Kind::Video, "AV1") => av1::probe(s, data),
        (Kind::Video, "VP8") => vpx::vp8(s, first),
        (Kind::Video, "VP9") => vpx::vp9(s, data),
        (Kind::Video, "MPEG Video") => mpegv::probe(s, data),
        (Kind::Video, "VC-1") => vc1::probe(s, data),
        (Kind::Video, "MPEG-4 Visual") => mpeg4v::probe(s, data),
        (Kind::Audio, "AAC") => aac::probe(s, data),
        (Kind::Audio, "MPEG Audio") => mpa::probe(s, first),
        (Kind::Audio, "AC-3" | "E-AC-3") => ac3::probe(s, first),
        (Kind::Audio, "TrueHD" | "MLP") => mlp::probe(s, first),
        (Kind::Audio, "DTS") => dts::probe(s, first),
        (Kind::Audio, "FLAC") => flac::probe(s, &data.config),
        (Kind::Audio, "Opus") => xiph::opus(s, &data.config),
        (Kind::Audio, "Vorbis") => xiph::vorbis(s, &data.config),
        (Kind::Audio, "ALAC") => alac(s, &data.config),
        _ => None,
    };
    if s.kind != Kind::Audio {
        return;
    }
    // Decoders make as many bits as they like of these.
    if matches!(format.as_str(), "Vorbis" | "AAC" | "MPEG Audio") {
        s.remove("BitDepth");
    }
    if matches!(format.as_str(), "WavPack" | "TTA") {
        s.set_new("Compression_Mode", "Lossless");
        s.set_new("BitRate_Mode", "VBR");
    }
}

fn alac(s: &mut Stream, config: &[u8]) -> Option<()> {
    s.set("Compression_Mode", "Lossless");
    s.set_new("BitRate_Mode", "VBR");
    s.set("BitDepth", config.get(5)?);
    s.set("Channel(s)", config.get(9)?);
    s.set("SamplingRate", crate::bits::be32(config, 20)?);
    Some(())
}

/// Front, side and back names for plain channel counts.
pub fn default_layout(s: &mut Stream, channels: u32) {
    let (positions, layout) = match channels {
        1 => ("Front: C", "M"),
        2 => ("Front: L R", "L R"),
        3 => ("Front: L C R", "L R C"),
        4 => ("Front: L R, Back: L R", "L R BL BR"),
        5 => ("Front: L C R, Back: L R", "L R C BL BR"),
        6 => ("Front: L C R, Side: L R, LFE", "L R C LFE Ls Rs"),
        7 => (
            "Front: L C R, Side: L R, Back: C, LFE",
            "L R C LFE Cs Ls Rs",
        ),
        8 => (
            "Front: L C R, Side: L R, Back: L R, LFE",
            "L R C LFE Lb Rb Ls Rs",
        ),
        _ => return,
    };
    s.set_new("ChannelPositions", positions);
    s.set_new("ChannelLayout", layout);
}

/// Splits a byte stream at its 00 00 01 start codes.
pub fn start_codes(bytes: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut at = 0;
    while at + 3 <= bytes.len() {
        // The third byte decides how far to jump.
        match bytes[at + 2] {
            1 if bytes[at] == 0 && bytes[at + 1] == 0 => {
                starts.push(at + 3);
                at += 3;
            }
            0 => at += 1,
            _ => at += 3,
        }
    }
    let ends = starts.iter().skip(1).map(|s| s - 3).chain([bytes.len()]);
    let units = starts.iter().zip(ends).map(|(&start, end)| {
        let mut unit = &bytes[start..end];
        while let [rest @ .., 0] = unit {
            unit = rest;
        }
        unit
    });
    units.filter(|unit| !unit.is_empty()).collect()
}

/// NAL units of a frame, split by start codes or by lengths of `size` bytes.
pub fn nal_units(frame: &[u8], size: Option<usize>) -> Vec<&[u8]> {
    let Some(size) = size else {
        return start_codes(frame);
    };
    let mut units = Vec::new();
    let mut at = 0;
    while let Some(len) = crate::bits::be(frame, at, size) {
        let start = at + size;
        let Some(end) = usize::try_from(len).ok().and_then(|l| l.checked_add(start)) else {
            break;
        };
        let Some(unit) = frame.get(start..end.min(frame.len())) else {
            break;
        };
        if !unit.is_empty() {
            units.push(unit);
        }
        at = end;
    }
    units
}

/// Removes the 03 bytes that keep start codes out of NAL units.
pub fn unescape(unit: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(unit.len());
    let mut zeros = 0;
    for &byte in unit {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

/// The messages in a SEI unit without its header: type and content.
pub fn sei_messages(body: &[u8]) -> Vec<(u32, &[u8])> {
    let mut messages = Vec::new();
    let mut at = 0;
    let number = |at: &mut usize| {
        let mut sum = 0u32;
        loop {
            let byte = *body.get(*at)?;
            *at += 1;
            sum = sum.checked_add(u32::from(byte))?;
            if byte != 255 {
                return Some(sum);
            }
        }
    };
    while at + 2 < body.len() {
        let (Some(kind), Some(size)) = (number(&mut at), number(&mut at)) else {
            break;
        };
        let end = (at + size as usize).min(body.len());
        messages.push((kind, &body[at..end]));
        at = end;
    }
    messages
}

/// Encoder name and settings that x264 and x265 leave in the stream.
pub fn encoder_message(s: &mut Stream, message: &[u8]) {
    let Some(text) = message.get(16..).map(crate::bits::text) else {
        return;
    };
    for name in ["x264", "x265"] {
        let Some(rest) = text.strip_prefix(name) else {
            continue;
        };
        // "x264 - core 165 r3222 - H.264 codec - …" and "x265 (build 224) - 4.4:[Linux] - …"
        let mut parts = rest.split(" - ").map(str::trim);
        let version = parts.find(|p| !p.is_empty() && !p.starts_with('('));
        let version = version.unwrap_or_default();
        s.set("Encoded_Library", format!("{name} - {version}"));
        s.set("Encoded_Library_Name", name);
        s.set("Encoded_Library_Version", version);
        if let Some((_, options)) = text.split_once("options: ") {
            // MediaInfo leaves these two of x265 out: the stream itself tells them.
            let known =
                |o: &&str| name == "x265" && (o.starts_with("bitdepth=") || o.starts_with("fps="));
            let options = options.trim().split(' ').filter(|o| !known(o));
            let options = options.collect::<Vec<_>>().join(" / ");
            s.set("Encoded_Library_Settings", options);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_codes_split_units() {
        let bytes = [0, 0, 0, 1, 9, 8, 0, 0, 1, 7, 0, 0, 0, 1, 6];
        assert_eq!(start_codes(&bytes), [&[9, 8][..], &[7], &[6]]);
        assert!(start_codes(&[0, 0]).is_empty());
    }

    #[test]
    fn units_with_wrong_lengths_are_cut() {
        assert_eq!(nal_units(&[0, 1, 5, 0, 9, 6], Some(2)), [&[5][..], &[6]]);
    }

    #[test]
    fn escapes_are_removed() {
        assert_eq!(unescape(&[1, 0, 0, 3, 1, 3]), [1, 0, 0, 1, 3]);
    }
}
