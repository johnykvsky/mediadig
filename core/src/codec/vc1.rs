//! VC-1, also known as Windows Media Video 9.

use super::avc::{set_pixel_ratio, set_rate, size};
use super::{Data, color, start_codes, unescape};
use crate::bits::Bits;
use crate::model::Stream;

pub fn probe(s: &mut Stream, data: &Data) -> Option<()> {
    s.set("Compression_Mode", "Lossy");
    let parts = std::iter::once(&data.config).chain(&data.frames);
    let units: Vec<&[u8]> = parts.flat_map(|part| start_codes(part)).collect();
    let Some(sequence) = units.iter().find(|u| u[0] == 0x0F && u.len() > 5) else {
        return simple(s, &data.config);
    };
    let head = self::sequence(s, &unescape(&sequence[1..]))?;
    let frames = units.iter().filter(|u| u[0] == 0x0D);
    let frames: Vec<Frame> = frames.filter_map(|u| frame(&u[1..], &head)).collect();
    // Films on discs are often marked as interlaced, but made of whole pictures.
    let whole = !frames.is_empty() && frames.iter().all(|f| !f.interlaced);
    if !head.interlaced || (whole && head.pulldown) {
        s.set("ScanType", "Progressive");
    } else {
        s.set("ScanType", "Interlaced");
        let first = frames.iter().find(|f| f.interlaced).or(frames.first());
        let top = first.is_none_or(|f| f.top_first);
        s.set("ScanOrder", if top { "TFF" } else { "BFF" });
    }
    Some(())
}

fn common(s: &mut Stream) {
    s.set("ColorSpace", "YUV");
    s.set("ChromaSubsampling", "4:2:0");
    s.set("BitDepth", 8);
}

/// The two smaller profiles have four bytes of setup and no start codes.
fn simple(s: &mut Stream, config: &[u8]) -> Option<()> {
    let profile = match Bits::new(config).u(2)? {
        0 => "Simple",
        1 => "Main",
        _ => return None,
    };
    s.set("Format_Profile", profile);
    common(s);
    s.set("ScanType", "Progressive");
    Some(())
}

struct Sequence {
    interlaced: bool,
    pulldown: bool,
    counter: bool,
    segmented: bool,
}

fn sequence(s: &mut Stream, body: &[u8]) -> Option<Sequence> {
    let mut b = Bits::new(body);
    if b.u(2)? != 3 {
        return None;
    }
    s.set("Format_Profile", "Advanced");
    s.set("Format_Level", b.u(3)?);
    b.skip(2 + 3 + 5 + 1)?;
    let (width, height) = ((b.u64(12)? + 1) * 2, (b.u64(12)? + 1) * 2);
    size(s, width, height);
    common(s);
    let (pulldown, interlaced, counter) = (b.flag()?, b.flag()?, b.flag()?);
    b.skip(2)?;
    let segmented = b.flag()?;
    let head = Sequence {
        interlaced,
        pulldown,
        counter,
        segmented,
    };
    let _ = display(s, &mut b, width, height);
    Some(head)
}

fn display(s: &mut Stream, b: &mut Bits, width: u64, height: u64) -> Option<()> {
    if b.flag()? {
        let shown = (b.u64(14)? + 1, b.u64(14)? + 1);
        if b.flag()? {
            const RATIOS: [(u32, u32); 13] = [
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
            ];
            let ratio = match b.u(4)? {
                15 => Some((b.u(8)? + 1, b.u(8)? + 1)),
                code => RATIOS.get((code as usize).wrapping_sub(1)).copied(),
            };
            if let Some((x, y)) = ratio {
                set_pixel_ratio(s, f64::from(x) / f64::from(y));
            }
        } else if shown != (width, height) {
            let wanted = shown.0 as f64 / shown.1 as f64;
            set_pixel_ratio(s, wanted * height as f64 / width as f64);
        }
        if b.flag()? {
            if b.flag()? {
                set_rate(s, u64::from(b.u(16)?) + 1, 32);
            } else {
                let rates = [24, 25, 30, 50, 60, 48, 72];
                let (rate, base) = (b.u(8)? as usize, b.u(4)?);
                if let Some(rate) = rates.get(rate.wrapping_sub(1)) {
                    match base {
                        2 => set_rate(s, rate * 1000, 1001),
                        _ => set_rate(s, *rate, 1),
                    }
                }
            }
        }
        if b.flag()? {
            let codes = [b.u(8)?, b.u(8)?, b.u(8)?];
            color::description(s, codes, color::From::Stream);
        }
    }
    if b.flag()? {
        let count = b.u(5)?;
        b.skip(4)?;
        let shift = b.u(4)? + 4;
        let mut sizes = Vec::new();
        for _ in 0..count {
            b.skip(16)?;
            sizes.push((((b.u64(16)? + 1) << shift) / 8).to_string());
        }
        s.set("BufferSize", sizes.join(" / "));
    }
    Some(())
}

struct Frame {
    interlaced: bool,
    top_first: bool,
}

fn frame(body: &[u8], head: &Sequence) -> Option<Frame> {
    let mut b = Bits::new(body);
    // 0: a whole picture, 10: interlaced lines, 11: two fields.
    let mode = match head.interlaced && b.flag()? {
        true => 1 + b.u(1)?,
        false => 0,
    };
    if mode == 2 {
        b.skip(3)?;
    } else {
        for _ in 0..4 {
            if !b.flag()? {
                break;
            }
        }
    }
    if head.counter {
        b.skip(8)?;
    }
    let mut top_first = true;
    if head.pulldown && head.interlaced && !head.segmented {
        top_first = b.flag()?;
    }
    Some(Frame {
        interlaced: mode > 0,
        top_first,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    #[test]
    fn advanced_profile() {
        let start = [
            0x00, 0x00, 0x01, 0x0F, 0xDB, 0xFE, 0x3B, 0xF2, 0x1B, 0xCA, 0x3B, 0xF8, 0x86, 0xF1,
            0x80, 0xC9, 0x0A, 0x2C, 0xA6, 0x27, 0x27, 0x04, 0x00, 0x00, 0x01, 0x0E, 0x1A, 0xDF,
            0xF8, 0x40, 0x00, 0x00, 0x01, 0x0D, 0xB4, 0x10, 0x80, 0xB9, 0xC8, 0x90, 0x84, 0x58,
        ];
        let data = Data {
            config: Vec::new(),
            frames: vec![start.to_vec()],
        };
        let mut s = Stream::new(Kind::Video);
        s.set("Format", "VC-1");
        probe(&mut s, &data);
        for (field, value) in [
            ("Format_Profile", "Advanced"),
            ("Width", "1920"),
            ("Height", "1080"),
            ("FrameRate_Num", "30000"),
            ("ScanType", "Interlaced"),
        ] {
            assert_eq!(s.get(field), Some(value), "{field}");
        }
    }
}
