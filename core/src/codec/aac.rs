//! AAC: the AudioSpecificConfig and ADTS headers.

use super::Data;
use crate::bits::Bits;
use crate::model::Stream;

pub const RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8000,
    7350,
];

pub fn probe(s: &mut Stream, data: &Data) -> Option<()> {
    s.set("Compression_Mode", "Lossy");
    if !data.config.is_empty() {
        return config(s, &data.config);
    }
    let frame = data.frames.first()?;
    if let Some(header) = adts(frame) {
        s.set("Format_Version", if header.mpeg2 { 2 } else { 4 });
        s.set("Format_AdditionalFeatures", object_name(header.object));
        fill(s, header.rate, header.channels);
        s.set("SamplesPerFrame", 1024);
    }
    Some(())
}

pub struct Adts {
    pub mpeg2: bool,
    pub object: u32,
    pub rate: u32,
    pub channels: u32,
    pub len: usize,
}

pub fn adts(bytes: &[u8]) -> Option<Adts> {
    let mut b = Bits::new(bytes);
    if b.u(12)? != 0xFFF {
        return None;
    }
    let mpeg2 = b.flag()?;
    if b.u(2)? != 0 {
        return None;
    }
    b.flag()?;
    let object = b.u(2)? + 1;
    let rate = *RATES.get(b.u(4)? as usize)?;
    b.flag()?;
    let channels = b.u(3)?;
    b.skip(4)?;
    let len = b.u(13)? as usize;
    (len >= 7).then_some(Adts {
        mpeg2,
        object,
        rate,
        channels,
        len,
    })
}

fn object_name(object: u32) -> &'static str {
    match object {
        1 => "Main",
        2 => "LC",
        3 => "SSR",
        4 => "LTP",
        5 => "SBR",
        6 => "Scalable",
        17 => "ER LC",
        23 => "ER LD",
        29 => "PS",
        39 => "ER ELD",
        42 => "USAC",
        _ => "",
    }
}

fn fill(s: &mut Stream, rate: u32, channels: u32) {
    s.set("SamplingRate", rate);
    let channels = if channels == 7 { 8 } else { channels };
    if channels > 0 {
        s.set("Channel(s)", channels);
        layout(s, channels);
    }
}

fn layout(s: &mut Stream, channels: u32) {
    let (positions, layout) = match channels {
        1 => ("Front: C", "M"),
        2 => ("Front: L R", "L R"),
        3 => ("Front: L C R", "C L R"),
        4 => ("Front: L C R, Back: C", "C L R Cb"),
        5 => ("Front: L C R, Side: L R", "C L R Ls Rs"),
        6 => ("Front: L C R, Side: L R, LFE", "C L R Ls Rs LFE"),
        8 => (
            "Front: L C R, Side: L R, Back: L R, LFE",
            "C L R Ls Rs Lb Rb LFE",
        ),
        _ => return,
    };
    s.set("ChannelPositions", positions);
    s.set("ChannelLayout", layout);
}

fn object(b: &mut Bits) -> Option<u32> {
    match b.u(5)? {
        31 => Some(b.u(6)? + 32),
        object => Some(object),
    }
}

fn rate(b: &mut Bits) -> Option<u32> {
    match b.u(4)? {
        15 => b.u(24),
        index => RATES.get(index as usize).copied(),
    }
}

fn config(s: &mut Stream, bytes: &[u8]) -> Option<()> {
    let mut b = Bits::new(bytes);
    let mut kind = object(&mut b)?;
    let mut sampling = rate(&mut b)?;
    let channels = b.u(4)?;
    let (mut sbr, mut ps, mut explicit) = (kind == 5 || kind == 29, kind == 29, None);
    if sbr {
        explicit = Some("Yes (NBC)");
        sampling = rate(&mut b)?;
        kind = object(&mut b)?;
    }
    let short = b.flag().unwrap_or(false);
    if !sbr && [1, 2, 3, 4].contains(&kind) {
        let _ = (|| {
            if b.flag()? {
                b.skip(14)?;
            }
            b.flag()?;
            if channels == 0 {
                return None;
            }
            // An extension that old decoders do not see.
            if b.u(11)? == 0x2B7 && object(&mut b)? == 5 {
                sbr = b.flag()?;
                explicit = Some(if sbr {
                    "Yes (Explicit)"
                } else {
                    "No (Explicit)"
                });
                if sbr {
                    sampling = rate(&mut b)?;
                    if b.u(11)? == 0x548 {
                        ps = b.flag()?;
                    }
                }
            }
            Some(())
        })();
    }
    if kind == 42 {
        s.set("Format", "USAC");
    }
    let name = object_name(kind);
    let features = match (sbr, ps) {
        (_, true) => format!("{name} SBR PS"),
        (true, _) => format!("{name} SBR"),
        _ => name.to_owned(),
    };
    s.set("Format_AdditionalFeatures", features);
    match (sbr, ps) {
        (_, true) => s.set("Format_Commercial_IfAny", "HE-AACv2"),
        (true, _) => s.set("Format_Commercial_IfAny", "HE-AAC"),
        _ => {}
    }
    if let Some(explicit) = explicit {
        s.set("Format_Settings_SBR", explicit);
    }
    if ps {
        s.set("Format_Settings_PS", "Yes (Implicit)");
    }
    let channels = if ps && channels == 1 { 2 } else { channels };
    fill(s, sampling, channels);
    let samples = if short { 960 } else { 1024 };
    s.set("SamplesPerFrame", if sbr { samples * 2 } else { samples });
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    #[test]
    fn he_aac_is_recognised() {
        let mut s = Stream::new(Kind::Audio);
        // Object 5 at 22050 Hz, stereo, extension at 44100 Hz, object 2.
        let bytes = [0b0010_1011, 0b1001_0010, 0b0000_1000];
        config(&mut s, &bytes).unwrap();
        assert_eq!(s.get("Format_AdditionalFeatures"), Some("LC SBR"));
        assert_eq!(s.get("SamplingRate"), Some("44100"));
        assert_eq!(s.get("Channel(s)"), Some("2"));
        assert_eq!(s.get("SamplesPerFrame"), Some("2048"));
    }
}
