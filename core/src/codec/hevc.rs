//! H.265.

use super::avc::{chroma_name, sample_ratio, set_pixel_ratio, set_rate, signal_type, size};
use super::{Data, color, encoder_message, nal_units, sei_messages, unescape};
use crate::bits::{Bits, be16};
use crate::model::Stream;

/// Reads `hvcC`: size of the lengths, and the units in it.
fn config(bytes: &[u8]) -> Option<(usize, Vec<&[u8]>)> {
    if bytes.len() < 23 || bytes.starts_with(&[0, 0]) {
        return None;
    }
    let size = usize::from(bytes[21] & 3) + 1;
    let mut units = Vec::new();
    let mut at = 23;
    for _ in 0..bytes[22] {
        let Some(count) = be16(bytes, at + 1) else {
            break;
        };
        at += 3;
        for _ in 0..count {
            let Some(len) = be16(bytes, at) else { break };
            let end = at + 2 + usize::from(len);
            let Some(unit) = bytes.get(at + 2..end) else {
                break;
            };
            units.push(unit);
            at = end;
        }
    }
    Some((size, units))
}

pub fn probe(s: &mut Stream, data: &Data) -> Option<()> {
    let (size, mut units) = match config(&data.config) {
        Some((size, units)) => (Some(size), units),
        None => (None, super::start_codes(&data.config)),
    };
    units.extend(data.frames.iter().flat_map(|f| nal_units(f, size)));
    s.set("ColorSpace", "YUV");
    let mut known = false;
    for unit in units {
        let unit = unescape(&unit[..unit.len().min(64 * 1024)]);
        let (Some(header), Some(body)) = (unit.first(), unit.get(2..)) else {
            continue;
        };
        match header >> 1 & 63 {
            33 if !known => known = read_sps(s, body).is_some(),
            39 => messages(s, body),
            _ => {}
        }
    }
    Some(())
}

fn messages(s: &mut Stream, body: &[u8]) {
    for (kind, message) in sei_messages(body) {
        match kind {
            5 => encoder_message(s, message),
            4 => color::t35(s, message),
            137 => {
                let _ = color::mastering_bytes(s, message, color::From::Stream);
            }
            144 => {
                if let (Some(max), Some(average)) = (be16(message, 0), be16(message, 2)) {
                    let from = color::From::Stream;
                    color::light_level(s, max.into(), average.into(), from);
                }
            }
            1 => match message.first().map(|b| b >> 4) {
                Some(1 | 3 | 5 | 9 | 11) if s.is("ScanType", "Interlaced") => {
                    s.set_new("ScanOrder", "TFF");
                }
                Some(2 | 4 | 6 | 10 | 12) if s.is("ScanType", "Interlaced") => {
                    s.set_new("ScanOrder", "BFF");
                }
                _ => {}
            },
            _ => {}
        }
    }
}

fn read_sps(s: &mut Stream, body: &[u8]) -> Option<()> {
    let mut b = Bits::new(body);
    b.skip(4)?;
    let layers = b.u(3)? as usize;
    b.flag()?;
    // General profile, tier and level.
    b.skip(2)?;
    let tier = b.flag()?;
    let profile = b.u(5)?;
    let compatible = b.u(32)?;
    let (progressive, interlaced) = (b.flag()?, b.flag()?);
    b.skip(2)?;
    let limits = [b.flag()?, b.flag()?, b.flag()?];
    b.skip(3)?;
    let intra = b.flag()?;
    b.skip(37)?;
    let level = b.u(8)?;
    let present: Vec<(bool, bool)> = (0..layers)
        .map(|_| Some((b.flag()?, b.flag()?)))
        .collect::<Option<_>>()?;
    if layers > 0 {
        b.skip((8 - layers) * 2)?;
    }
    for (profile, level) in present {
        b.skip(if profile { 88 } else { 0 } + if level { 8 } else { 0 })?;
    }
    b.ue()?;
    let chroma = b.ue()?;
    if chroma == 3 {
        b.flag()?;
    }
    let (stored_width, stored_height) = (u64::from(b.ue()?), u64::from(b.ue()?));
    let (mut width, mut height) = (stored_width, stored_height);
    if b.flag()? {
        let crop = [b.ue()?, b.ue()?, b.ue()?, b.ue()?].map(u64::from);
        let unit_x = if chroma == 1 || chroma == 2 { 2 } else { 1 };
        let unit_y = if chroma == 1 { 2 } else { 1 };
        width = width.saturating_sub((crop[0] + crop[1]) * unit_x);
        height = height.saturating_sub((crop[2] + crop[3]) * unit_y);
    }
    let depth = b.ue()?.saturating_add(8);
    b.ue()?;

    // Old encoders set only the compatibility flags.
    let profile = match profile {
        0 if compatible >> 29 & 1 == 1 => 2,
        0 if compatible >> 30 & 1 == 1 => 1,
        profile => profile,
    };
    let range;
    let name = match profile {
        // The limits of the profile are in its name: "Main 4:2:2 10 Intra".
        4 => {
            let chroma = match chroma {
                2 => " 4:2:2",
                3 => " 4:4:4",
                _ => "",
            };
            let depth = match limits {
                [_, _, true] => "",
                [_, true, _] => " 10",
                [true, ..] => " 12",
                _ => " 16",
            };
            let intra = if intra { " Intra" } else { "" };
            range = format!("Main{chroma}{depth}{intra}");
            &range
        }
        1 => "Main",
        2 => "Main 10",
        3 => "Main Still",
        5 => "High Throughput",
        6 => "Multiview Main",
        7 => "Scalable Main",
        9 => "Screen Content",
        _ => "",
    };
    s.set("Format_Profile", name);
    s.set("Format_Level", format!("{}", f64::from(level) / 30.0));
    s.set("Format_Tier", if tier { "High" } else { "Main" });
    s.set("ChromaSubsampling", chroma_name(chroma));
    s.set("BitDepth", depth);
    size(s, width, height);
    if stored_width != width {
        s.set("Stored_Width", stored_width);
    }
    if stored_height != height {
        s.set("Stored_Height", stored_height);
    }
    match (progressive, interlaced) {
        (true, false) => s.set("ScanType", "Progressive"),
        (false, true) => s.set("ScanType", "Interlaced"),
        _ => {}
    }
    let _ = read_rest(s, &mut b, layers);
    Some(())
}

/// Everything up to the VUI has to be read to find it.
fn read_rest(s: &mut Stream, b: &mut Bits, layers: usize) -> Option<()> {
    let poc_bits = b.ue()? as usize + 4;
    let all = b.flag()?;
    for _ in 0..if all { layers + 1 } else { 1 } {
        b.ue()?;
        b.ue()?;
        b.ue()?;
    }
    for _ in 0..6 {
        b.ue()?;
    }
    if b.flag()? && b.flag()? {
        skip_scaling_lists(b)?;
    }
    b.skip(2)?;
    if b.flag()? {
        b.skip(8)?;
        b.ue()?;
        b.ue()?;
        b.flag()?;
    }
    let sets = b.ue()?.min(64) as usize;
    let mut sizes = Vec::with_capacity(sets);
    for set in 0..sets {
        let size = reference_set(b, set, &sizes)?;
        sizes.push(size);
    }
    if b.flag()? {
        for _ in 0..b.ue()?.min(32) {
            b.skip(poc_bits + 1)?;
        }
    }
    b.skip(2)?;
    if !b.flag()? {
        return None;
    }
    // VUI
    if b.flag()? {
        let ratio = sample_ratio(b)?;
        set_pixel_ratio(s, ratio);
    }
    if b.flag()? {
        b.flag()?;
    }
    if b.flag()? {
        signal_type(s, b)?;
    }
    if b.flag()? {
        b.ue()?;
        b.ue()?;
    }
    b.skip(3)?;
    if b.flag()? {
        for _ in 0..4 {
            b.ue()?;
        }
    }
    if b.flag()? {
        let (tick, scale) = (b.u(32)?, b.u(32)?);
        set_rate(s, scale.into(), tick.into());
    }
    Some(())
}

fn skip_scaling_lists(b: &mut Bits) -> Option<()> {
    for size in 0..4 {
        for _ in 0..if size == 3 { 2 } else { 6 } {
            if !b.flag()? {
                b.ue()?;
                continue;
            }
            if size > 1 {
                b.se()?;
            }
            for _ in 0..64.min(1 << (4 + size * 2)) {
                b.se()?;
            }
        }
    }
    Some(())
}

/// Skips a short-term reference picture set and returns how many pictures it has.
fn reference_set(b: &mut Bits, index: usize, sizes: &[usize]) -> Option<usize> {
    if index > 0 && b.flag()? {
        b.flag()?;
        b.ue()?;
        let mut size = 0;
        for _ in 0..=sizes[index - 1] {
            let used = b.flag()?;
            if used || b.flag()? {
                size += 1;
            }
        }
        return Some(size);
    }
    let (negative, positive) = (b.ue()?, b.ue()?);
    if negative > 16 || positive > 16 {
        return None;
    }
    for _ in 0..negative + positive {
        b.ue()?;
        b.flag()?;
    }
    Some((negative + positive) as usize)
}
