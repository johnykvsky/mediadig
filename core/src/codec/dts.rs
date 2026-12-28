//! DTS: the core frame, and signs of the HD extensions after it.

use crate::bits::Bits;
use crate::model::Stream;

pub struct Header {
    pub len: usize,
    pub samples: u32,
    pub rate: u32,
    bit_rate: u32,
    mode: u32,
    lfe: bool,
    depth: u32,
}

pub fn parse(bytes: &[u8]) -> Option<Header> {
    const RATES: [u32; 16] = [
        0, 8000, 16_000, 32_000, 0, 0, 11_025, 22_050, 44_100, 0, 0, 12_000, 24_000, 48_000, 0, 0,
    ];
    const KBPS: [u32; 25] = [
        32, 56, 64, 96, 112, 128, 192, 224, 256, 320, 384, 448, 512, 576, 640, 768, 960, 1024,
        1152, 1280, 1344, 1408, 1411, 1472, 1509,
    ];
    if bytes.get(..4)? != [0x7F, 0xFE, 0x80, 0x01] {
        return None;
    }
    let mut b = Bits::new(&bytes[4..]);
    b.skip(6)?;
    let has_crc = b.flag()?;
    let samples = (b.u(7)? + 1) * 32;
    let len = b.u(14)? as usize + 1;
    let mode = b.u(6)?;
    let rate = RATES[b.u(4)? as usize];
    let bit_rate = KBPS.get(b.u(5)? as usize).map_or(0, |k| k * 1000);
    b.skip(10)?;
    let lfe = b.u(2)?;
    b.flag()?;
    b.skip(if has_crc { 16 } else { 0 })?;
    b.skip(1 + 4 + 2)?;
    let depth = [16, 16, 20, 20, 24, 24, 24, 24][b.u(3)? as usize];
    (len >= 96 && rate > 0).then_some(Header {
        len,
        samples,
        rate,
        bit_rate,
        mode,
        lfe: lfe == 1 || lfe == 2,
        depth,
    })
}

pub fn probe(s: &mut Stream, frame: &[u8]) -> Option<()> {
    s.set("Compression_Mode", "Lossy");
    let start = crate::bits::find(frame, &[0x7F, 0xFE, 0x80, 0x01])?;
    let header = parse(&frame[start..])?;
    fill(s, &header);
    let rest = frame.get(start + header.len..).unwrap_or_default();
    let rest = &rest[..rest.len().min(64 * 1024)];
    if rest.starts_with(&[0x64, 0x58, 0x20, 0x25]) {
        extension(s, rest);
    }
    Some(())
}

/// The extension frame has parts with marks of their own.
fn extension(s: &mut Stream, bytes: &[u8]) {
    let has = |mark: [u8; 4]| crate::bits::find(bytes, &mark).is_some();
    let lossless = has([0x41, 0xA2, 0x95, 0x47]);
    let (features, name) = if lossless && has([0x02, 0x00, 0x08, 0x50]) {
        ("XLL X", "DTS-HD MA + DTS:X")
    } else if lossless {
        ("XLL", "DTS-HD Master Audio")
    } else if has([0x65, 0x5E, 0x31, 0x5E]) {
        ("XBR", "DTS-HD High Resolution Audio")
    } else {
        return;
    };
    s.set("Format_AdditionalFeatures", features);
    s.set("Format_Commercial_IfAny", name);
    // The rate in the header is that of the core only.
    s.remove("BitRate");
    if lossless {
        s.set("Compression_Mode", "Lossless");
        s.set("BitRate_Mode", "VBR");
    }
}

pub fn fill(s: &mut Stream, h: &Header) {
    const POSITIONS: [(&str, &str, u32); 10] = [
        ("Front: C", "M", 1),
        ("Dual mono", "M M", 2),
        ("Front: L R", "L R", 2),
        ("Front: L R", "L R", 2),
        ("Front: L R", "Lt Rt", 2),
        ("Front: L C R", "C L R", 3),
        ("Front: L R, Back: C", "L R Cs", 3),
        ("Front: L C R, Back: C", "C L R Cs", 4),
        ("Front: L R, Side: L R", "L R Ls Rs", 4),
        ("Front: L C R, Side: L R", "C L R Ls Rs", 5),
    ];
    s.set("Compression_Mode", "Lossy");
    s.set("Format_Settings_Mode", 16);
    s.set("Format_Settings_Endianness", "Big");
    s.set("BitDepth", h.depth);
    s.set("SamplingRate", h.rate);
    s.set("SamplesPerFrame", h.samples);
    s.set("BitRate_Mode", "CBR");
    if h.bit_rate > 0 {
        s.set("BitRate", h.bit_rate);
    }
    if let Some((positions, layout, channels)) = POSITIONS.get(h.mode as usize) {
        let (more, last) = if h.lfe { (", LFE", " LFE") } else { ("", "") };
        s.set("Channel(s)", channels + u32::from(h.lfe));
        s.set("ChannelPositions", format!("{positions}{more}"));
        s.set("ChannelLayout", format!("{layout}{last}"));
    }
}
