//! AV1: the sequence header and metadata units.

use super::avc::{set_rate, size};
use super::{Data, color};
use crate::bits::Bits;
use crate::model::Stream;

pub fn probe(s: &mut Stream, data: &Data) -> Option<()> {
    // `av1C` has four bytes before its units.
    let config = data.config.get(4..).unwrap_or_default();
    let mut known = false;
    for part in std::iter::once(config).chain(data.frames.iter().map(Vec::as_slice)) {
        for (kind, body) in units(part) {
            match kind {
                1 if !known => known = sequence(s, body).is_some(),
                5 => {
                    let _ = metadata(s, body);
                }
                _ => {}
            }
        }
    }
    Some(())
}

/// A variable length number: value and size.
fn leb128(bytes: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0;
    for (at, &byte) in bytes.iter().take(8).enumerate() {
        value |= u64::from(byte & 0x7F) << (at * 7);
        if byte & 0x80 == 0 {
            return Some((value, at + 1));
        }
    }
    None
}

fn units(mut bytes: &[u8]) -> Vec<(u8, &[u8])> {
    let mut units = Vec::new();
    while let Some(&header) = bytes.first() {
        let start = if header & 4 != 0 { 2 } else { 1 };
        let Some(rest) = bytes.get(start..) else {
            break;
        };
        let (len, used) = match header & 2 != 0 {
            true => match leb128(rest) {
                Some((len, used)) => (len as usize, used),
                None => break,
            },
            false => (rest.len(), 0),
        };
        let rest = &rest[used..];
        let (unit, next) = rest.split_at(len.min(rest.len()));
        units.push((header >> 3 & 15, unit));
        bytes = next;
    }
    units
}

fn sequence(s: &mut Stream, body: &[u8]) -> Option<()> {
    let mut b = Bits::new(body);
    let profile = b.u(3)?;
    b.flag()?;
    let reduced = b.flag()?;
    let (level, mut tier) = if reduced {
        (b.u(5)?, false)
    } else {
        let (mut delay_bits, mut decoder_model) = (0, false);
        if b.flag()? {
            let (tick, scale) = (b.u(32)?, b.u(32)?);
            if b.flag()? {
                set_rate(s, scale.into(), u64::from(tick) * (u64::from(b.ue()?) + 1));
            }
            decoder_model = b.flag()?;
            if decoder_model {
                delay_bits = b.u(5)? as usize + 1;
                b.skip(42)?;
            }
        }
        let display_delay = b.flag()?;
        let mut first = None;
        for _ in 0..=b.u(5)? {
            b.skip(12)?;
            let level = b.u(5)?;
            let tier = if level > 7 { b.flag()? } else { false };
            if decoder_model && b.flag()? {
                b.skip(delay_bits * 2 + 1)?;
            }
            if display_delay && b.flag()? {
                b.skip(4)?;
            }
            first.get_or_insert((level, tier));
        }
        first?
    };
    tier &= level > 7;
    let (width_bits, height_bits) = (b.u(4)? as usize + 1, b.u(4)? as usize + 1);
    let (width, height) = (b.u64(width_bits)? + 1, b.u64(height_bits)? + 1);
    let name = ["Main", "High", "Professional"].get(profile as usize);
    s.set("Format_Profile", name.copied().unwrap_or_default());
    s.set(
        "Format_Level",
        format!("{}.{}", 2 + (level >> 2), level & 3),
    );
    if tier {
        s.set("Format_Tier", "High");
    }
    size(s, width, height);
    if !reduced && b.flag()? {
        b.skip(7)?;
    }
    b.skip(3)?;
    if !reduced {
        b.skip(4)?;
        let order_hint = b.flag()?;
        if order_hint {
            b.skip(2)?;
        }
        let screen_content = if b.flag()? { 2 } else { b.u(1)? };
        if screen_content > 0 && !b.flag()? {
            b.flag()?;
        }
        if order_hint {
            b.skip(3)?;
        }
    }
    b.skip(3)?;
    colors(s, &mut b, profile)
}

fn colors(s: &mut Stream, b: &mut Bits, profile: u32) -> Option<()> {
    let high = b.flag()?;
    let depth = match (profile, high) {
        (2, true) if b.flag()? => 12,
        (_, true) => 10,
        _ => 8,
    };
    s.set("BitDepth", depth);
    let mono = profile != 1 && b.flag()?;
    let codes = match b.flag()? {
        true => Some([b.u(8)?, b.u(8)?, b.u(8)?]),
        false => None,
    };
    s.set("ColorSpace", if mono { "Y" } else { "YUV" });
    if codes == Some([1, 13, 0]) {
        s.set("ChromaSubsampling", "4:4:4");
        color::range(s, true, color::From::Stream);
    } else {
        color::range(s, b.flag()?, color::From::Stream);
        let chroma = match profile {
            _ if mono => "4:0:0",
            0 => "4:2:0",
            1 => "4:4:4",
            _ if depth < 12 => "4:2:2",
            _ => match (b.flag()?, b.flag()?) {
                (true, true) => "4:2:0",
                (true, false) => "4:2:2",
                _ => "4:4:4",
            },
        };
        s.set("ChromaSubsampling", chroma);
    }
    if let Some(codes) = codes.filter(|c| *c != [2, 2, 2]) {
        color::description(s, codes, color::From::Stream);
    }
    Some(())
}

fn metadata(s: &mut Stream, body: &[u8]) -> Option<()> {
    let (kind, used) = leb128(body)?;
    let mut b = Bits::new(body.get(used..)?);
    match kind {
        1 => color::light_level(s, b.u(16)?, b.u(16)?, color::From::Stream),
        2 => {
            // Red, green, blue in 1/65536, luminance in 1/256 and 1/16384.
            let mut points = [0; 8];
            for at in [4, 5, 0, 1, 2, 3, 6, 7] {
                points[at] = (f64::from(b.u(16)?) * 50_000.0 / 65_536.0).round() as u16;
            }
            let max = u64::from(b.u(32)?) * 10_000 / 256;
            let min = u64::from(b.u(32)?) * 10_000 / 16_384;
            let max = u32::try_from(max).ok()?;
            color::mastering(s, points, max, min as u32, color::From::Stream);
        }
        4 => color::t35(s, body.get(used..)?),
        _ => {}
    }
    Some(())
}
