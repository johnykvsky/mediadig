//! AC-3 and E-AC-3.

use crate::bits::Bits;
use crate::model::Stream;

const POSITIONS: [&str; 8] = [
    "Dual mono",
    "Front: C",
    "Front: L R",
    "Front: L C R",
    "Front: L R, Back: C",
    "Front: L C R, Back: C",
    "Front: L R, Side: L R",
    "Front: L C R, Side: L R",
];
const LAYOUTS: [[&str; 2]; 8] = [
    ["M M", "1+1 LFE"],
    ["M", "C LFE"],
    ["L R", "L R LFE"],
    ["L R C", "L R C LFE"],
    ["L R S", "L R S LFE"],
    ["L R C Cs", "L R C LFE Cs"],
    ["L R Ls Rs", "L R LFE Ls Rs"],
    ["L R C Ls Rs", "L R C LFE Ls Rs"],
];
const CHANNELS: [u32; 8] = [2, 1, 2, 3, 3, 4, 4, 5];

pub struct Header {
    pub enhanced: bool,
    /// Extra channels of an E-AC-3 program are in frames of their own.
    pub dependent: bool,
    pub len: usize,
    pub rate: u32,
    pub samples: u32,
    bit_rate: u32,
    bsid: u32,
    mode: usize,
    lfe: bool,
    dialnorm: u32,
    surround: Option<u32>,
    service: Option<u32>,
    /// Channels that a dependent frame adds, and how complex its objects are.
    added: u32,
    objects: Option<u32>,
}

/// Bits of the channel map of a dependent frame that stand for channels which the main
/// frame cannot have, with their number.
const ADDED: [(u32, u32); 10] = [
    (5, 2),
    (6, 2),
    (7, 1),
    (8, 1),
    (9, 2),
    (10, 2),
    (11, 2),
    (12, 1),
    (13, 2),
    (14, 1),
];

/// The rest of an E-AC-3 header, up to the note about objects at its end.
fn details(b: &mut Bits, kind: u32, mode: usize, lfe: bool, code: u32) -> Option<(u32, u32)> {
    // Whether a value of so many bits follows is said by a bit of its own.
    fn optional(b: &mut Bits, bits: usize) -> Option<()> {
        if b.flag()? { b.skip(bits) } else { Some(()) }
    }
    let mut added = 0;
    let blocks = [1, 2, 3, 6][code as usize];
    optional(b, 8)?;
    if mode == 0 {
        b.skip(5)?;
        optional(b, 8)?;
    }
    if kind == 1 && b.flag()? {
        let map = b.u(16)?;
        let present = ADDED.iter().filter(|(at, _)| map >> (15 - at) & 1 == 1);
        added = present.map(|(_, count)| count).sum();
    }
    let objects = |b: &mut Bits| {
        if b.flag()? {
            if mode > 2 {
                b.skip(2)?;
                b.skip(if mode & 1 != 0 { 6 } else { 0 })?;
            }
            b.skip(if mode & 4 != 0 { 6 } else { 0 })?;
            if lfe {
                optional(b, 5)?;
            }
            if kind == 0 {
                optional(b, 6)?;
                if mode == 0 {
                    optional(b, 6)?;
                }
                optional(b, 6)?;
                match b.u(2)? {
                    1 => b.skip(5)?,
                    2 => b.skip(12)?,
                    3 => {
                        let len = b.u(5)? as usize + 2;
                        b.skip(len * 8)?;
                    }
                    _ => {}
                }
                if mode < 2 {
                    optional(b, 14)?;
                    if mode == 0 {
                        optional(b, 14)?;
                    }
                }
                if b.flag()? {
                    match blocks {
                        1 => b.skip(5)?,
                        _ => {
                            for _ in 0..blocks {
                                optional(b, 5)?;
                            }
                        }
                    }
                }
            }
        }
        if b.flag()? {
            b.skip(5)?;
            b.skip(if mode == 2 { 4 } else { 0 })?;
            b.skip(if mode >= 6 { 2 } else { 0 })?;
            optional(b, 8)?;
            if mode == 0 {
                optional(b, 8)?;
            }
            b.skip(1)?;
        }
        if kind == 0 && blocks != 6 {
            b.skip(1)?;
        }
        if kind == 2 && (blocks == 6 || b.flag()?) {
            b.skip(6)?;
        }
        if !b.flag()? || b.u(6)? < 1 {
            return None;
        }
        b.skip(7)?;
        if b.flag()? { b.u(8) } else { None }
    };
    let objects = objects(b).unwrap_or(0);
    Some((added, objects))
}

pub fn parse(bytes: &[u8]) -> Option<Header> {
    const RATES: [u32; 3] = [48_000, 44_100, 32_000];
    const KBPS: [u32; 19] = [
        32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
    ];
    if bytes.get(..2)? != [0x0B, 0x77] {
        return None;
    }
    let bsid = u32::from(bytes.get(5)? >> 3);
    let mut b = Bits::new(&bytes[2..]);
    if bsid > 10 {
        if bsid > 16 {
            return None;
        }
        let kind = b.u(2)?;
        b.skip(3)?;
        let len = (b.u(11)? as usize + 1) * 2;
        let (rate, code) = match b.u(2)? {
            3 => (RATES.get(b.u(2)? as usize)? / 2, 3),
            code => (RATES[code as usize], b.u(2)?),
        };
        let blocks = [1, 2, 3, 6][code as usize];
        let (mode, lfe) = (b.u(3)? as usize, b.flag()?);
        b.skip(5)?;
        let dialnorm = b.u(5)?;
        let samples = blocks * 256;
        let (added, objects) = details(&mut b, kind, mode, lfe, code).unwrap_or((0, 0));
        let bit_rate = (len as u64 * 8 * u64::from(rate) / u64::from(samples)) as u32;
        return Some(Header {
            enhanced: true,
            dependent: kind == 1,
            len,
            rate,
            samples,
            bit_rate,
            bsid,
            mode,
            lfe,
            dialnorm,
            surround: None,
            service: None,
            added,
            objects: Some(objects).filter(|o| *o > 0),
        });
    }
    b.skip(16)?;
    let (rate_code, size_code) = (b.u(2)? as usize, b.u(6)? as usize);
    let rate = *RATES.get(rate_code)?;
    let kbps = *KBPS.get(size_code / 2)?;
    let words = match rate_code {
        0 => kbps * 2,
        1 => kbps * 96_000 / 44_100 + (size_code as u32 & 1),
        _ => kbps * 3,
    };
    b.skip(5)?;
    let service = b.u(3)?;
    let mode = b.u(3)? as usize;
    if mode & 1 != 0 && mode != 1 {
        b.skip(2)?;
    }
    if mode & 4 != 0 {
        b.skip(2)?;
    }
    let surround = if mode == 2 { Some(b.u(2)?) } else { None };
    let (lfe, dialnorm) = (b.flag()?, b.u(5)?);
    Some(Header {
        enhanced: false,
        dependent: false,
        len: words as usize * 2,
        // Very old streams have half or a quarter of the rate.
        rate: rate >> bsid.saturating_sub(8),
        samples: 1536,
        bit_rate: (kbps * 1000) >> bsid.saturating_sub(8),
        bsid,
        mode,
        lfe,
        dialnorm,
        surround,
        service: Some(service),
        added: 0,
        objects: None,
    })
}

pub fn probe(s: &mut Stream, frame: &[u8]) -> Option<()> {
    s.set("Compression_Mode", "Lossy");
    let start = crate::bits::find(frame, &[0x0B, 0x77])?;
    let mut header = parse(&frame[start..])?;
    // More channels follow in a dependent frame.
    let mut dependent = false;
    let mut at = start + header.len;
    while let Some(next) = frame.get(at..).and_then(parse).filter(|h| h.dependent) {
        dependent = true;
        header.added += next.added;
        header.objects = header.objects.or(next.objects);
        header.bit_rate += next.bit_rate;
        at += next.len;
    }
    fill(s, &header);
    let atmos = header.objects.is_some();
    if dependent && !header.enhanced {
        // An AC-3 stream for old players, with the rest in E-AC-3.
        let name = "Dolby Digital Plus";
        s.set("Format_Profile", "Blu-ray Disc");
        s.set("Format_Commercial_IfAny", name);
    }
    if dependent || atmos {
        let features = match (dependent, atmos) {
            (true, true) => "Dep JOC",
            (true, false) => "Dep",
            _ => "JOC",
        };
        s.set("Format_AdditionalFeatures", features);
    }
    if let Some(objects) = header.objects {
        let name = "Dolby Digital Plus with Dolby Atmos";
        s.set("Format_Commercial_IfAny", name);
        let shown = ("Complexity index".to_owned(), objects.to_string());
        s.extra_as("ComplexityIndex", &objects.to_string(), Some(shown));
    }
    Some(())
}

fn fill(s: &mut Stream, h: &Header) {
    let (format, commercial) = match h.enhanced {
        true => ("E-AC-3", "Dolby Digital Plus"),
        false => ("AC-3", "Dolby Digital"),
    };
    s.set("Format", format);
    s.set_new("Format_Commercial_IfAny", commercial);
    s.set("Format_Settings_Endianness", "Big");
    s.set("Compression_Mode", "Lossy");
    s.set("BitRate_Mode", "CBR");
    s.set("BitRate", h.bit_rate);
    s.set("SamplingRate", h.rate);
    s.set("SamplesPerFrame", h.samples);
    let lfe = usize::from(h.lfe);
    let channels = CHANNELS[h.mode] + u32::from(h.lfe);
    if h.added > 0 {
        let all = channels + h.added;
        s.set("Channel(s)", all);
        if (all, h.mode, h.lfe) == (8, 7, true) {
            let positions = "Front: L C R, Side: L R, Back: L R, LFE";
            s.set("ChannelPositions", positions);
            s.set("ChannelLayout", "L R C LFE Ls Rs Lb Rb");
        }
    } else {
        s.set("Channel(s)", channels);
        let positions = POSITIONS[h.mode];
        let ending = if h.lfe { ", LFE" } else { "" };
        s.set("ChannelPositions", format!("{positions}{ending}"));
        s.set("ChannelLayout", LAYOUTS[h.mode][lfe]);
    }
    let service = match h.service {
        Some(1) => "ME",
        Some(2) => "VI",
        Some(3) => "HI",
        Some(4) => "D",
        Some(5) => "C",
        Some(6) => "E",
        Some(7) => "VO",
        _ => "CM",
    };
    s.set("ServiceKind", service);
    s.extra_as("bsid", &h.bsid.to_string(), None);
    let level = if h.dialnorm == 0 { 31 } else { h.dialnorm };
    let shown = ("Dialog Normalization".to_owned(), format!("-{level} dB"));
    s.extra_as("dialnorm", &format!("-{level}"), Some(shown));
    if let Some(surround) = h.surround {
        s.extra_as("dsurmod", &surround.to_string(), None);
        if surround == 2 {
            s.set("Format_Settings_Mode", "Dolby Surround");
        }
    }
    s.extra_as("acmod", &h.mode.to_string(), None);
    s.extra_as("lfeon", &lfe.to_string(), None);
}
