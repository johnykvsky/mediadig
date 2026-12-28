//! TrueHD and MLP. Every few frames there is a "major sync" with all details.

use crate::bits::{Bits, find};
use crate::model::Stream;

const MARK: [u8; 3] = [0xF8, 0x72, 0x6F];

/// A frame starts with its length; the mark comes after four bytes.
pub fn recognise(bytes: &[u8]) -> bool {
    bytes.get(4..7) == Some(&MARK) && bytes.get(7).is_some_and(|b| [0xBA, 0xBB].contains(b))
}

/// Length of the frame in bytes.
fn len(bytes: &[u8]) -> Option<usize> {
    let len = usize::from(crate::bits::be16(bytes, 0)? & 0xFFF) * 2;
    (len >= 4).then_some(len)
}

fn rate(code: u32) -> Option<u32> {
    let base = if code & 8 == 0 { 48_000 } else { 44_100 };
    (code & 7 <= 2).then(|| base << (code & 7))
}

/// Channel groups in the order of their bits: names, place, how many.
const GROUPS: [(&str, u32); 13] = [
    ("L R", 2),
    ("C", 1),
    ("LFE", 1),
    ("Ls Rs", 2),
    ("Tfl Tfr", 2),
    ("Lsc Rsc", 2),
    ("Lb Rb", 2),
    ("Cb", 1),
    ("Tc", 1),
    ("Lsd Rsd", 2),
    ("Lw Rw", 2),
    ("Tfc", 1),
    ("LFE2", 1),
];

pub fn probe(s: &mut Stream, frame: &[u8]) -> Option<()> {
    s.set("Compression_Mode", "Lossless");
    s.set("BitRate_Mode", "VBR");
    let start = find(frame, &MARK)?;
    let body = &frame[start + 3..];
    let true_hd = *body.first()? == 0xBA;
    let mut b = Bits::new(&body[1..]);
    let (rate, channels);
    if true_hd {
        s.set("Format", "MLP FBA");
        s.set("Format_Commercial_IfAny", "Dolby TrueHD");
        rate = self::rate(b.u(4)?)?;
        b.skip(8)?;
        let six = b.u(5)?;
        b.skip(2)?;
        // Players with more channels use the second list, if there is one.
        let groups = match b.u(13)? {
            0 => six,
            eight => eight,
        };
        channels = layout(s, groups);
    } else {
        s.set("Format", "MLP");
        s.set("Format_Commercial_IfAny", "MLP Lossless");
        if let Some(depth) = [16, 20, 24].get(b.u(4)? as usize) {
            s.set("BitDepth", depth);
        }
        b.skip(4)?;
        rate = self::rate(b.u(4)?)?;
        b.skip(4 + 11)?;
        const COUNTS: [u32; 21] = [
            1, 2, 3, 4, 3, 4, 5, 3, 4, 5, 4, 5, 6, 4, 5, 4, 5, 6, 5, 5, 6,
        ];
        channels = COUNTS.get(b.u(5)? as usize).copied().unwrap_or(0);
    }
    if channels > 0 {
        s.set("Channel(s)", channels);
    }
    s.set("SamplingRate", rate);
    s.set("SamplesPerFrame", 40 * (rate / 44_100));
    // Signature, flags, reserved, and whether the rate changes.
    b.skip(16 * 3 + 1)?;
    s.set(
        "BitRate_Maximum",
        u64::from(b.u(15)?) * u64::from(rate) / 16,
    );
    b.skip(4 + 2 + 2)?;
    let atmos = b.u(8)? & 0x80 != 0;
    if !true_hd || !atmos {
        return Some(());
    }
    s.set("Format_AdditionalFeatures", "16-ch");
    s.set("Format_Commercial_IfAny", "Dolby TrueHD with Dolby Atmos");
    b.skip(63)?;
    if b.flag()? {
        b.skip(4 + 5 + 6)?;
        let channels = b.u(5)? + 1;
        // Only objects, and perhaps a bass channel next to them.
        if b.flag()? {
            let bass = b.flag()?;
            objects(s, channels - u32::from(bass), bass);
        }
    }
    Some(())
}

pub fn objects(s: &mut Stream, count: u32, bass: bool) {
    let mut add = |name: &str, label: &str, value: String, shown: &str| {
        let shown = Some((label.to_owned(), shown.to_owned()));
        s.extra_as(name, &value, shown);
    };
    let text = count.to_string();
    add(
        "NumberOfDynamicObjects",
        "Number of dynamic objects",
        text.clone(),
        &text,
    );
    if bass {
        add(
            "BedChannelCount",
            "Bed channel count",
            "1".into(),
            "1 channel",
        );
        let label = "Bed channel configuration";
        add("BedChannelConfiguration", label, "LFE".into(), "LFE");
    }
}

/// Fills the layout fields and gives the number of channels.
fn layout(s: &mut Stream, groups: u32) -> u32 {
    let has = |at: usize| groups >> at & 1 == 1;
    let present = || (0..GROUPS.len()).filter(|&at| has(at)).map(|at| GROUPS[at]);
    if groups == 0b10 {
        s.set("ChannelPositions", "Front: C");
        s.set("ChannelLayout", "M");
        return 1;
    }
    // Left and right, centre, and bass come first in the original too.
    let names: Vec<&str> = present().map(|g| g.0).collect();
    s.set("ChannelLayout", names.join(" "));
    let mut positions = Vec::new();
    match (has(0), has(1)) {
        (true, true) => positions.push("Front: L C R"),
        (true, false) => positions.push("Front: L R"),
        (false, true) => positions.push("Front: C"),
        _ => {}
    }
    for (at, name) in [
        (3, "Side: L R"),
        (6, "Back: L R"),
        (7, "Back: C"),
        (5, "Screen: L R"),
        (10, "Wide: L R"),
        (9, "Side direct: L R"),
        (4, "High: L R"),
        (11, "High: C"),
        (8, "Top: C"),
        (2, "LFE"),
        (12, "LFE2"),
    ] {
        if has(at) {
            positions.push(name);
        }
    }
    s.set("ChannelPositions", positions.join(", "));
    present().map(|g| g.1).sum()
}

/// Counts the frames, which have no fixed size.
pub fn count(bytes: &[u8]) -> u64 {
    let (mut at, mut count) = (0, 0);
    while let Some(len) = bytes.get(at..).and_then(len) {
        at += len;
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    #[test]
    fn atmos_header() {
        let frame = [
            0x22, 0x38, 0x44, 0x67, 0xF8, 0x72, 0x6F, 0xBA, 0x00, 0x67, 0x80, 0x4F, 0xB7, 0x52,
            0x10, 0x00, 0x00, 0x00, 0x89, 0xFA, 0x43, 0xFC, 0x00, 0x35, 0x4B, 0x4F, 0xE9, 0x07,
            0xE9, 0x01, 0x1F, 0xC6, 0xBC, 0x00, 0x3E, 0xA4, 0x20, 0x68, 0x21, 0x0D, 0x21, 0x62,
            0x22, 0x22, 0xF1, 0xEA, 0x44, 0xA0,
        ];
        assert!(recognise(&frame));
        let mut s = Stream::new(Kind::Audio);
        probe(&mut s, &frame);
        for (field, value) in [
            ("Format", "MLP FBA"),
            ("Format_Commercial_IfAny", "Dolby TrueHD with Dolby Atmos"),
            ("Format_AdditionalFeatures", "16-ch"),
            ("BitRate_Maximum", "7662000"),
            ("SamplingRate", "48000"),
            ("Channel(s)", "8"),
        ] {
            assert_eq!(s.get(field), Some(value), "{field}");
        }
    }
}
