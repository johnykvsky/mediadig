//! VP8 and VP9.

use super::avc::size;
use super::{Data, color};
use crate::bits::{Bits, le16};
use crate::model::Stream;

pub fn vp8(s: &mut Stream, frame: &[u8]) -> Option<()> {
    s.set("ColorSpace", "YUV");
    s.set("BitDepth", 8);
    s.set("Compression_Mode", "Lossy");
    if frame.first()? & 1 == 0 && frame.get(3..6)? == [0x9D, 0x01, 0x2A] {
        let (width, height) = (le16(frame, 6)? & 0x3FFF, le16(frame, 8)? & 0x3FFF);
        size(s, width.into(), height.into());
    }
    Some(())
}

pub fn vp9(s: &mut Stream, data: &Data) -> Option<()> {
    let mut b = Bits::new(data.frames.first()?);
    if b.u(2)? != 2 {
        return None;
    }
    let profile = b.u(1)? | b.u(1)? << 1;
    if profile == 3 {
        b.flag()?;
    }
    s.set("Format_Profile", profile);
    let (repeated, not_key) = (b.flag()?, b.flag()?);
    if repeated || not_key {
        return None;
    }
    b.skip(2)?;
    if b.u(24)? != 0x49_83_42 {
        return None;
    }
    let depth = match profile {
        0 | 1 => 8,
        _ if b.flag()? => 12,
        _ => 10,
    };
    s.set("BitDepth", depth);
    let space = b.u(3)?;
    let chroma = if space == 7 {
        s.set("ColorSpace", "RGB");
        if profile & 1 == 1 {
            b.flag()?;
        }
        "4:4:4"
    } else {
        s.set("ColorSpace", "YUV");
        color::range(s, b.flag()?, color::From::Stream);
        match profile & 1 {
            0 => "4:2:0",
            _ => {
                let (x, y) = (b.flag()?, b.flag()?);
                b.flag()?;
                match (x, y) {
                    (true, false) => "4:2:2",
                    (false, true) => "4:4:0",
                    _ => "4:4:4",
                }
            }
        }
    };
    s.set("ChromaSubsampling", chroma);
    size(s, u64::from(b.u(16)?) + 1, u64::from(b.u(16)?) + 1);
    Some(())
}
