//! MPEG-1 and MPEG-2 video.

use super::avc::{set_pixel_ratio, set_rate, size};
use super::{Data, color, start_codes};
use crate::bits::Bits;
use crate::model::Stream;

pub fn probe(s: &mut Stream, data: &Data) -> Option<()> {
    s.set("ColorSpace", "YUV");
    s.set("Compression_Mode", "Lossy");
    let all: Vec<u8> = data
        .config
        .iter()
        .chain(data.frames.iter().flatten())
        .copied()
        .collect();
    let mut seen = Seen::default();
    for unit in start_codes(&all) {
        let body = &unit[1..];
        let _ = match unit[0] {
            0xB3 if !seen.sequence => {
                seen.sequence = true;
                sequence(s, body, &mut seen)
            }
            0xB5 => extension(s, body, &mut seen),
            0xB8 => group(s, body, &mut seen),
            0x00 => picture(body, &mut seen),
            _ => None,
        };
    }
    if !seen.sequence {
        return None;
    }
    if seen.variable == Some(true) && seen.bit_rate > 0 && seen.mpeg2 {
        s.set("BitRate_Mode", "VBR");
        s.set("BitRate_Maximum", seen.bit_rate);
    }
    // Not before the extension, which can change it.
    set_rate(s, seen.rate.0, seen.rate.1);
    if !seen.mpeg2 {
        s.set("Format_Version", 1);
        s.set("ChromaSubsampling", "4:2:0");
        s.set("BitDepth", 8);
        s.set("ScanType", "Progressive");
    }
    let has_b = seen.kinds.contains(&3);
    s.set("Format_Settings_BVOP", if has_b { "Yes" } else { "No" });
    let custom = if seen.matrix { "Custom" } else { "Default" };
    s.set("Format_Settings_Matrix", custom);
    if let Some((distance, len)) = pattern(&seen.kinds) {
        let gop = match distance {
            Some(distance) => format!("M={distance}, N={len}"),
            None => format!("N={len}"),
        };
        s.set("Format_Settings_GOP", gop);
    }
    if seen.mpeg2 {
        if seen.progressive {
            s.set("ScanType", "Progressive");
        } else {
            s.set("ScanType", "Interlaced");
            s.set("ScanOrder", if seen.top_first { "TFF" } else { "BFF" });
        }
    }
    Some(())
}

/// Pictures from one reference picture to the next, and from one I picture to the next.
/// A group is complete only if another I picture follows. The first group can be shorter
/// than the others, so the last complete one counts.
fn pattern(kinds: &[u32]) -> Option<(Option<usize>, usize)> {
    let places = |wanted: fn(u32) -> bool| -> Vec<usize> {
        let all = kinds.iter().enumerate();
        all.filter(|(_, kind)| wanted(**kind))
            .map(|(at, _)| at)
            .collect()
    };
    let last_step = |places: &[usize]| match places {
        [.., before, last] => Some(last - before),
        _ => None,
    };
    let len = last_step(&places(|kind| kind == 1))?;
    let references = places(|kind| kind != 3);
    let distance = last_step(&references).filter(|_| kinds.contains(&3));
    Some((distance, len))
}

#[derive(Default)]
struct Seen {
    sequence: bool,
    mpeg2: bool,
    progressive: bool,
    picture_extension: bool,
    top_first: bool,
    matrix: bool,
    aspect: u32,
    size: (u64, u64),
    bit_rate: u32,
    /// The first picture says that the bit rate changes.
    variable: Option<bool>,
    rate: (u64, u64),
    /// Picture types in the order of the stream: 1 is I, 2 is P, 3 is B.
    kinds: Vec<u32>,
    groups: usize,
}

fn sequence(s: &mut Stream, body: &[u8], seen: &mut Seen) -> Option<()> {
    let mut b = Bits::new(body);
    seen.size = (b.u64(12)?, b.u64(12)?);
    seen.aspect = b.u(4)?;
    seen.rate = match b.u(4)? {
        1 => (24_000, 1001),
        2 => (24, 1),
        3 => (25, 1),
        4 => (30_000, 1001),
        5 => (30, 1),
        6 => (50, 1),
        7 => (60_000, 1001),
        8 => (60, 1),
        _ => (0, 1),
    };
    let rate = b.u(18)?;
    if rate == 0x3FFFF {
        s.set("BitRate_Mode", "VBR");
    } else {
        seen.bit_rate = rate * 400;
    }
    b.flag()?;
    s.set("BufferSize", u64::from(b.u(10)?) * 2048);
    b.flag()?;
    let intra = b.flag()?;
    if intra {
        b.skip(512)?;
    }
    seen.matrix = intra | b.flag()?;
    size(s, seen.size.0, seen.size.1);
    finish_sequence(s, seen);
    Some(())
}

fn finish_sequence(s: &mut Stream, seen: &Seen) {
    let (width, height) = seen.size;
    let shape = match seen.aspect {
        2 => 4.0 / 3.0,
        3 => 16.0 / 9.0,
        4 => 2.21,
        _ => 0.0,
    };
    s.set(
        "Standard",
        match (seen.size, seen.rate) {
            ((720, 576), (25, 1)) => "PAL",
            ((720, 480), (30_000, 1001) | (24_000, 1001)) => "NTSC",
            _ => "",
        },
    );
    if height > 0 && width > 0 && shape > 0.0 {
        if !s.has("PixelAspectRatio") {
            s.set("DisplayAspectRatio", format!("{shape:.3}"));
        }
        set_pixel_ratio(s, shape * height as f64 / width as f64);
    }
}

fn extension(s: &mut Stream, body: &[u8], seen: &mut Seen) -> Option<()> {
    let mut b = Bits::new(body);
    match b.u(4)? {
        1 if !seen.mpeg2 => {
            seen.mpeg2 = true;
            b.flag()?;
            let (profile, level) = (b.u(3)?, b.u(4)?);
            seen.progressive = b.flag()?;
            let chroma = b.u(2)?;
            let profile = match profile {
                1 => "High",
                2 => "Spatially Scalable",
                3 => "SNR Scalable",
                4 => "Main",
                5 => "Simple",
                _ => "4:2:2",
            };
            let level = match level {
                4 => "High",
                6 => "High 1440",
                8 => "Main",
                10 => "Low",
                5 if profile == "4:2:2" => "Main",
                2 if profile == "4:2:2" => "High",
                _ => "",
            };
            s.set("Format_Version", 2);
            s.set("Format_Profile", profile);
            s.set("Format_Level", level);
            s.set("BitDepth", 8);
            s.set("ChromaSubsampling", super::avc::chroma_name(chroma));
            b.skip(4 + 12 + 1 + 8 + 1)?;
            seen.rate.0 *= u64::from(b.u(2)?) + 1;
            seen.rate.1 *= u64::from(b.u(5)?) + 1;
        }
        2 => {
            b.skip(3)?;
            if b.flag()? {
                let codes = [b.u(8)?, b.u(8)?, b.u(8)?];
                color::description(s, codes, color::From::Stream);
            }
        }
        8 if !seen.picture_extension => {
            seen.picture_extension = true;
            b.skip(16)?;
            let precision = b.u(2)? + 8;
            b.skip(2)?;
            seen.top_first = b.flag()?;
            s.extra_as("intra_dc_precision", &precision.to_string(), None);
            b.skip(6)?;
            b.flag()?;
            // Progressive pictures in an interlaced sequence count as progressive.
            seen.progressive |= b.flag()?;
        }
        _ => {}
    }
    Some(())
}

fn group(s: &mut Stream, body: &[u8], seen: &mut Seen) -> Option<()> {
    // Zeros at the end are lost when the stream is split.
    let body = [body, &[0; 4]].concat();
    let mut b = Bits::new(&body);
    let drop_frame = b.flag()?;
    let (hours, minutes) = (b.u(5)?, b.u(6)?);
    b.flag()?;
    let (seconds, frames) = (b.u(6)?, b.u(6)?);
    let closed = b.flag()?;
    if seen.groups == 0 {
        let colon = if drop_frame { ';' } else { ':' };
        let code = format!("{hours:02}:{minutes:02}:{seconds:02}{colon}{frames:02}");
        s.set("TimeCode_FirstFrame", code);
        s.set("TimeCode_Source", "Group of pictures header");
        s.set("Gop_OpenClosed", if closed { "Closed" } else { "Open" });
    } else if seen.groups == 1 {
        let (first, now) = (s.is("Gop_OpenClosed", "Closed"), closed);
        if first != now {
            let name = |closed| if closed { "Closed" } else { "Open" };
            s.set("Gop_OpenClosed_FirstFrame", name(first));
            s.set("Gop_OpenClosed", name(now));
        }
    }
    seen.groups += 1;
    Some(())
}

fn picture(body: &[u8], seen: &mut Seen) -> Option<()> {
    let mut b = Bits::new(body);
    b.skip(10)?;
    seen.kinds.push(b.u(3)?);
    let delay = b.u(16)?;
    seen.variable.get_or_insert(delay == 0xFFFF);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_of_groups() {
        // I P BB P BB, then two usual groups: I BB P BB
        let kinds = [1, 2, 3, 3, 2, 3, 3, 1, 3, 3, 2, 3, 3, 1, 3, 3, 2];
        assert_eq!(pattern(&kinds), Some((Some(3), 6)));
        assert_eq!(pattern(&[1, 2, 2, 1, 2]), Some((None, 3)));
        assert_eq!(pattern(&[1, 2, 2]), None);
    }

    #[test]
    fn the_extension_changes_the_frame_rate() {
        // 24 frames per second, halved by the extension.
        let head = [0, 0, 1, 0xB3, 40, 1, 104, 0x32, 0xFF, 0xFF, 0xE0, 0x18];
        let extension = [0, 0, 1, 0xB5, 0x14, 0x82, 0, 1, 0, 1];
        let mut s = Stream::new(crate::model::Kind::Video);
        let data = Data {
            config: [&head[..], &extension].concat(),
            ..Default::default()
        };
        probe(&mut s, &data);
        assert_eq!(s.get("FrameRate_Num"), Some("12"));
    }
}
