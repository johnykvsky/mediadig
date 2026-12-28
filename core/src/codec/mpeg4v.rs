//! MPEG-4 Visual: DivX, Xvid and the like.

use super::avc::{set_pixel_ratio, set_rate, size};
use super::{Data, start_codes};
use crate::bits::Bits;
use crate::model::Stream;

pub fn probe(s: &mut Stream, data: &Data) -> Option<()> {
    s.set("ColorSpace", "YUV");
    s.set("Compression_Mode", "Lossy");
    let mut layer = false;
    let mut has_b = None;
    let parts = std::iter::once(&data.config).chain(&data.frames);
    for unit in parts.flat_map(|part| start_codes(part)) {
        let body = &unit[1..];
        match unit[0] {
            0x20..=0x2F if !layer => layer = video_layer(s, body).is_some(),
            0xB0 => profile(s, *body.first()?),
            0xB2 => {
                let text = crate::bits::text(body);
                // Lavc writes its name with a build number, Xvid only a number.
                let name = match text.strip_prefix("XviD") {
                    Some(build) => format!("XviD {}", build.trim_start_matches('0')),
                    None => text,
                };
                s.set_new("Encoded_Library", name.replace("Lavcv", "Lavc"));
            }
            0xB6 => {
                let b_frame = body.first().is_some_and(|b| b >> 6 == 2);
                *has_b.get_or_insert(false) |= b_frame;
            }
            _ => {}
        }
    }
    if let Some(has_b) = has_b.filter(|_| layer) {
        s.set("Format_Settings_BVOP", if has_b { "Yes" } else { "No" });
    }
    Some(())
}

fn profile(s: &mut Stream, code: u8) {
    let (name, level) = match code {
        0x01..=0x03 => ("Simple", code.to_string()),
        0x04 => ("Simple", "4a".to_owned()),
        0x05 => ("Simple", "5".to_owned()),
        0x06 => ("Simple", "6".to_owned()),
        0x08 => ("Simple", "0".to_owned()),
        0x32..=0x34 => ("Main", (code & 15).to_string()),
        0x42 => ("N-bit", "2".to_owned()),
        0xB1..=0xB4 => ("Advanced Coding Efficiency", (code & 15).to_string()),
        0xF0..=0xF5 => ("Advanced Simple", (code & 15).to_string()),
        0xF7 => ("Advanced Simple", "3b".to_owned()),
        _ => return,
    };
    s.set("Format_Profile", name);
    s.set("Format_Level", level);
}

fn video_layer(s: &mut Stream, body: &[u8]) -> Option<()> {
    let mut b = Bits::new(body);
    b.flag()?;
    b.skip(8)?;
    let version = if b.flag()? { b.u(7)? >> 3 } else { 1 };
    let ratio = match b.u(4)? {
        1 => 1.0,
        2 => 12.0 / 11.0,
        3 => 10.0 / 11.0,
        4 => 16.0 / 11.0,
        5 => 40.0 / 33.0,
        15 => {
            let (x, y) = (b.u(8)?, b.u(8)?);
            if y == 0 {
                0.0
            } else {
                f64::from(x) / f64::from(y)
            }
        }
        _ => 0.0,
    };
    if b.flag()? {
        b.skip(3)?;
        if b.flag()? {
            b.skip(79)?;
        }
    }
    if b.u(2)? != 0 {
        return None;
    }
    b.flag()?;
    let resolution = b.u(16)?;
    b.flag()?;
    if b.flag()? {
        let bits = 32 - resolution.saturating_sub(1).leading_zeros();
        set_rate(s, resolution.into(), b.u64(bits.max(1) as usize)?);
    }
    b.flag()?;
    let width = b.u64(13)?;
    b.flag()?;
    let height = b.u64(13)?;
    b.flag()?;
    let interlaced = b.flag()?;
    b.flag()?;
    let sprites = b.u(if version == 1 { 1 } else { 2 })?;
    set_pixel_ratio(s, ratio);
    size(s, width, height);
    s.set("ChromaSubsampling", "4:2:0");
    s.set(
        "ScanType",
        if interlaced {
            "Interlaced"
        } else {
            "Progressive"
        },
    );
    let mut warps = 0;
    if sprites == 1 {
        b.skip(56)?;
    }
    if sprites > 0 {
        warps = b.u(6)?;
        b.skip(3)?;
        if sprites == 1 {
            b.flag()?;
        }
    }
    s.set("Format_Settings_GMC", warps);
    let mut depth = 8;
    if b.flag()? {
        b.skip(4)?;
        depth = b.u(4)?;
    }
    s.set("BitDepth", depth);
    let mpeg_matrix = b.flag()?;
    let mut custom = false;
    if mpeg_matrix {
        for _ in 0..2 {
            if b.flag()? {
                custom = true;
                for _ in 0..64 {
                    if b.u(8)? == 0 {
                        break;
                    }
                }
            }
        }
    }
    let matrix = match (mpeg_matrix, custom) {
        (false, _) => "Default (H.263)",
        (true, false) => "Default (MPEG)",
        (true, true) => "Custom",
    };
    s.set("Format_Settings_Matrix", matrix);
    let quarter = version != 1 && b.flag()?;
    s.set("Format_Settings_QPel", if quarter { "Yes" } else { "No" });
    Some(())
}
