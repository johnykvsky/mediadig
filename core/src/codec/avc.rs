//! H.264.

use super::{Data, color, encoder_message, nal_units, sei_messages, unescape};
use crate::bits::Bits;
use crate::model::Stream;

struct Sps {
    progressive: bool,
    mbaff: bool,
    separate_planes: bool,
    frame_num_bits: usize,
    hrd: bool,
    pic_struct: bool,
    hrd_bits: usize,
}

/// Reads `avcC`: size of the lengths, and the units in it.
fn config(bytes: &[u8]) -> Option<(usize, Vec<&[u8]>)> {
    if *bytes.first()? != 1 {
        return None;
    }
    let size = usize::from(bytes.get(4)? & 3) + 1;
    let mut units = Vec::new();
    let mut at = 5;
    for mask in [0x1F, 0xFF] {
        let Some(count) = bytes.get(at) else { break };
        at += 1;
        for _ in 0..count & mask {
            let Some(len) = crate::bits::be16(bytes, at) else {
                break;
            };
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
    let mut sps = None;
    let mut fields = false;
    for unit in units {
        // Slices are long, and only their start matters.
        let unit = unescape(&unit[..unit.len().min(64 * 1024)]);
        let Some((header, body)) = unit.split_first() else {
            continue;
        };
        match header & 31 {
            7 if sps.is_none() => sps = read_sps(s, body),
            8 => {
                let _ = read_pps(s, body);
            }
            6 => {
                for (kind, message) in sei_messages(body) {
                    match (kind, &sps) {
                        (5, _) => encoder_message(s, message),
                        (4, _) => color::t35(s, message),
                        (1, Some(sps)) => {
                            let _ = read_timing(s, sps, message);
                        }
                        (137, _) => {
                            let _ = color::mastering_bytes(s, message, color::From::Stream);
                        }
                        (144, _) => {
                            let level = |at| crate::bits::be16(message, at).map(u32::from);
                            if let (Some(max), Some(average)) = (level(0), level(2)) {
                                color::light_level(s, max, average, color::From::Stream);
                            }
                        }
                        _ => {}
                    }
                }
            }
            1 | 5 if !fields => {
                fields = sps.as_ref().and_then(|sps| is_field(sps, body)) == Some(true);
            }
            _ => {}
        }
    }
    let sps = sps?;
    if sps.progressive {
        s.set("ScanType", "Progressive");
        s.remove("ScanOrder");
    } else if fields {
        s.set("ScanType", "Interlaced");
        s.set("ScanType_StoreMethod", "SeparatedFields");
    } else {
        s.set("ScanType", if sps.mbaff { "MBAFF" } else { "Interlaced" });
    }
    Some(())
}

fn is_field(sps: &Sps, slice: &[u8]) -> Option<bool> {
    let mut b = Bits::new(slice);
    b.ue()?; // first_mb_in_slice
    b.ue()?; // slice_type
    b.ue()?; // pic_parameter_set_id
    if sps.separate_planes {
        b.skip(2)?;
    }
    b.skip(sps.frame_num_bits)?;
    if sps.progressive {
        return Some(false);
    }
    b.flag()
}

/// The order of the fields.
fn read_timing(s: &mut Stream, sps: &Sps, message: &[u8]) -> Option<()> {
    if !sps.pic_struct || sps.progressive {
        return None;
    }
    let mut b = Bits::new(message);
    if sps.hrd {
        b.skip(sps.hrd_bits)?;
    }
    match b.u(4)? {
        1 | 3 | 5 => s.set_new("ScanOrder", "TFF"),
        2 | 4 | 6 => s.set_new("ScanOrder", "BFF"),
        _ => {}
    }
    Some(())
}

fn read_pps(s: &mut Stream, body: &[u8]) -> Option<()> {
    let mut b = Bits::new(body);
    b.ue()?;
    b.ue()?;
    let cabac = b.flag()?;
    s.set_new("Format_Settings_CABAC", if cabac { "Yes" } else { "No" });
    Some(())
}

fn profile_name(profile: u32, constraints: u32) -> &'static str {
    match profile {
        44 => "CAVLC 4:4:4 Intra",
        66 if constraints & 0x40 != 0 => "Constrained Baseline",
        66 => "Baseline",
        77 => "Main",
        88 => "Extended",
        100 if constraints & 0x0C == 0x0C => "Constrained High",
        100 if constraints & 0x08 != 0 => "Progressive High",
        100 => "High",
        110 if constraints & 0x10 != 0 => "High 10 Intra",
        110 => "High 10",
        122 if constraints & 0x10 != 0 => "High 4:2:2 Intra",
        122 => "High 4:2:2",
        244 if constraints & 0x10 != 0 => "High 4:4:4 Intra",
        244 => "High 4:4:4 Predictive",
        118 => "Multiview High",
        128 => "Stereo High",
        _ => "",
    }
}

pub fn chroma_name(chroma: u32) -> &'static str {
    match chroma {
        0 => "4:0:0",
        1 => "4:2:0",
        2 => "4:2:2",
        3 => "4:4:4",
        _ => "",
    }
}

fn read_sps(s: &mut Stream, body: &[u8]) -> Option<Sps> {
    let mut b = Bits::new(body);
    let (profile, constraints, level) = (b.u(8)?, b.u(8)?, b.u(8)?);
    b.ue()?;
    let (mut chroma, mut depth, mut separate_planes) = (1, 8, false);
    if [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135].contains(&profile) {
        chroma = b.ue()?;
        if chroma == 3 {
            separate_planes = b.flag()?;
        }
        depth = b.ue()?.saturating_add(8);
        b.ue()?;
        b.flag()?;
        if b.flag()? {
            for list in 0..if chroma == 3 { 12 } else { 8 } {
                if b.flag()? {
                    skip_scaling_list(&mut b, if list < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    let frame_num_bits = b.ue()? as usize + 4;
    match b.ue()? {
        0 => {
            b.ue()?;
        }
        1 => {
            b.flag()?;
            b.se()?;
            b.se()?;
            for _ in 0..b.ue()?.min(255) {
                b.se()?;
            }
        }
        _ => {}
    }
    let references = b.ue()?;
    b.flag()?;
    let (columns, rows) = (u64::from(b.ue()?) + 1, u64::from(b.ue()?) + 1);
    let progressive = b.flag()?;
    let mbaff = if progressive { false } else { b.flag()? };
    b.flag()?;
    let fields = if progressive { 1 } else { 2 };
    let (stored_width, stored_height) = (columns * 16, rows * 16 * fields);
    let (mut width, mut height) = (stored_width, stored_height);
    if b.flag()? {
        let crop = [b.ue()?, b.ue()?, b.ue()?, b.ue()?].map(u64::from);
        let unit_x = if chroma == 1 || chroma == 2 { 2 } else { 1 };
        let unit_y = if chroma == 1 { 2 } else { 1 } * fields;
        width = width.saturating_sub((crop[0] + crop[1]) * unit_x);
        height = height.saturating_sub((crop[2] + crop[3]) * unit_y);
    }
    s.set("Format_Profile", profile_name(profile, constraints));
    let level = match level {
        9 => "1b".to_owned(),
        11 if constraints & 0x10 != 0 && profile < 100 => "1b".to_owned(),
        level if level % 10 == 0 => (level / 10).to_string(),
        level => format!("{}.{}", level / 10, level % 10),
    };
    s.set("Format_Level", level);
    s.set("Format_Settings_RefFrames", references);
    s.set("ChromaSubsampling", chroma_name(chroma));
    s.set("BitDepth", depth);
    size(s, width, height);
    if stored_width != width {
        s.set("Stored_Width", stored_width);
    }
    if stored_height != height {
        s.set("Stored_Height", stored_height);
    }
    let mut sps = Sps {
        progressive,
        mbaff,
        separate_planes,
        frame_num_bits,
        hrd: false,
        pic_struct: false,
        hrd_bits: 0,
    };
    if b.flag()? {
        // The rest is optional: what was read until here stays valid.
        let _ = read_vui(s, &mut b, &mut sps);
    }
    Some(sps)
}

/// Sizes from the stream. The container's own size, if any, wins.
pub fn size(s: &mut Stream, width: u64, height: u64) {
    s.set_new("Width", width);
    s.set_new("Height", height);
    s.set("Sampled_Width", width);
    s.set("Sampled_Height", height);
}

fn skip_scaling_list(b: &mut Bits, size: usize) -> Option<()> {
    let (mut last, mut next) = (8, 8);
    for _ in 0..size {
        if next != 0 {
            next = (last + b.se()?).rem_euclid(256);
        }
        if next != 0 {
            last = next;
        }
    }
    Some(())
}

/// Shape of pixels as width / height.
pub fn sample_ratio(b: &mut Bits) -> Option<f64> {
    const RATIOS: [(u32, u32); 17] = [
        (0, 1),
        (1, 1),
        (12, 11),
        (10, 11),
        (16, 11),
        (40, 33),
        (24, 11),
        (20, 11),
        (32, 11),
        (80, 33),
        (18, 11),
        (15, 11),
        (64, 33),
        (160, 99),
        (4, 3),
        (3, 2),
        (2, 1),
    ];
    let code = b.u(8)? as usize;
    let (x, y) = match RATIOS.get(code) {
        Some(ratio) => *ratio,
        None if code == 255 => (b.u(16)?, b.u(16)?),
        None => (0, 1),
    };
    Some(if y == 0 {
        0.0
    } else {
        f64::from(x) / f64::from(y)
    })
}

pub fn set_pixel_ratio(s: &mut Stream, ratio: f64) {
    if ratio > 0.0 {
        s.set_new("PixelAspectRatio", format!("{ratio:.3}"));
    }
}

/// The video signal type, which H.264 and H.265 have in common.
pub fn signal_type(s: &mut Stream, b: &mut Bits) -> Option<()> {
    let standard = match b.u(3)? {
        0 => "Component",
        1 => "PAL",
        2 => "NTSC",
        3 => "SECAM",
        4 => "MAC",
        _ => "",
    };
    s.set("Standard", standard);
    color::range(s, b.flag()?, color::From::Stream);
    if b.flag()? {
        let codes = [b.u(8)?, b.u(8)?, b.u(8)?];
        color::description(s, codes, color::From::Stream);
    }
    Some(())
}

fn read_vui(s: &mut Stream, b: &mut Bits, sps: &mut Sps) -> Option<()> {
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
    if b.flag()? {
        let (tick, scale) = (b.u(32)?, b.u(32)?);
        b.flag()?;
        // Two ticks are one frame.
        set_rate(s, u64::from(scale), u64::from(tick) * 2);
    }
    for _ in 0..2 {
        if b.flag()? {
            sps.hrd = true;
            sps.hrd_bits = read_hrd(b)?;
        }
    }
    if sps.hrd {
        b.flag()?;
    }
    sps.pic_struct = b.flag()?;
    Some(())
}

/// Frame rate from the stream, for containers that have none.
pub fn set_rate(s: &mut Stream, num: u64, den: u64) {
    if num == 0 || den == 0 || s.has("FrameRate") || s.has("FrameRate_Num") {
        return;
    }
    let (mut a, mut b) = (num, den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let (num, den) = (num / a, den / a);
    if num as f64 / den as f64 <= 1000.0 {
        s.set("FrameRate_Num", num);
        s.set("FrameRate_Den", den);
    }
}

fn read_hrd(b: &mut Bits) -> Option<usize> {
    let count = b.ue()?.min(31);
    b.skip(8)?;
    for _ in 0..=count {
        b.ue()?;
        b.ue()?;
        b.flag()?;
    }
    b.skip(5)?;
    let bits = b.u(5)? + 1 + b.u(5)? + 1;
    b.skip(5)?;
    Some(bits as usize)
}
