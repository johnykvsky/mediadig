//! MPEG audio: MP1, MP2 and MP3.

use crate::bits::{be16, be32};
use crate::model::Stream;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Header {
    /// 1, 2, or 3 for the unofficial 2.5.
    pub version: u32,
    pub layer: u32,
    pub bit_rate: u32,
    pub rate: u32,
    pub mode: u32,
    pub mode_extension: u32,
    pub emphasis: u32,
    pub len: usize,
}

impl Header {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        const RATES: [[u32; 15]; 5] = [
            [
                0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
            ],
            [
                0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
            ],
            [
                0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ],
            [
                0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
            ],
            [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
        ];
        let word = be32(bytes, 0)?;
        if word >> 21 != 0x7FF {
            return None;
        }
        let version = match word >> 19 & 3 {
            0 => 3,
            2 => 2,
            3 => 1,
            _ => return None,
        };
        let layer = 4 - (word >> 17 & 3);
        if layer == 4 {
            return None;
        }
        let table = match (version, layer) {
            (1, layer) => layer as usize - 1,
            (_, 1) => 3,
            _ => 4,
        };
        let bit_rate = RATES[table].get((word >> 12 & 15) as usize)? * 1000;
        let rate = [44_100, 48_000, 32_000].get((word >> 10 & 3) as usize)? >> (version - 1);
        if bit_rate == 0 {
            return None;
        }
        let padding = word >> 9 & 1;
        let len = match (layer, version) {
            (1, _) => (12 * bit_rate / rate + padding) * 4,
            (3, 2 | 3) => 72 * bit_rate / rate + padding,
            _ => 144 * bit_rate / rate + padding,
        };
        Some(Self {
            version,
            layer,
            bit_rate,
            rate,
            mode: word >> 6 & 3,
            mode_extension: word >> 4 & 3,
            emphasis: word & 3,
            len: len as usize,
        })
    }

    pub fn samples(&self) -> u32 {
        match (self.layer, self.version) {
            (1, _) => 384,
            (3, 2 | 3) => 576,
            _ => 1152,
        }
    }

    /// Frames of one stream agree in these.
    pub fn same_stream(&self, other: &Self) -> bool {
        (self.version, self.layer, self.rate) == (other.version, other.layer, other.rate)
    }

    fn channels(&self) -> u32 {
        if self.mode == 3 { 1 } else { 2 }
    }
}

/// The frame at this place, if another one or the end of the data follows it.
fn frame_at(bytes: &[u8], at: usize) -> Option<Header> {
    let header = Header::parse(bytes.get(at..)?)?;
    let next = at + header.len;
    let follows = match bytes.get(next..next + 4) {
        Some(next) => Header::parse(next).is_some_and(|next| next.same_stream(&header)),
        None => next == bytes.len(),
    };
    follows.then_some(header)
}

/// The first of at least two frames in a row, or of one that ends the data. For data that is
/// known to be MPEG audio; see `find_start` for the rest.
pub fn first_frame(bytes: &[u8]) -> Option<(usize, Header)> {
    (0..bytes.len().saturating_sub(3)).find_map(|at| Some((at, frame_at(bytes, at)?)))
}

/// Where the music starts in a file that may not be MPEG audio at all, at most `limit` bytes in.
///
/// Other data often has two headers at the right distance by chance, so after bytes that are not
/// audio more frames must follow, or frames up to the end.
pub fn find_start(bytes: &[u8], limit: usize) -> Option<(usize, Header)> {
    const ENOUGH: usize = 10;
    if let Some(header) = frame_at(bytes, 0) {
        return Some((0, header));
    }
    (0..bytes.len().min(limit + 1)).find_map(|at| {
        let header = Header::parse(&bytes[at..])?;
        let mut next = at;
        let mut frames = 0;
        while frames < ENOUGH
            && let Some(frame) = bytes.get(next..).and_then(Header::parse)
            && frame.same_stream(&header)
        {
            next += frame.len;
            frames += 1;
        }
        let whole = frames >= 2 && next == bytes.len();
        (frames == ENOUGH || whole).then_some((at, header))
    })
}

/// What encoders write into an empty first frame.
#[derive(Default, Debug)]
pub struct Info {
    pub vbr: bool,
    pub frames: Option<u32>,
    pub bytes: Option<u32>,
    pub library: String,
    /// Samples to cut off at the start and end.
    pub delay: u32,
    pub padding: u32,
}

pub fn info(frame: &[u8], header: &Header) -> Option<Info> {
    let side = match (header.version, header.channels()) {
        (1, 2) => 32,
        (1, _) => 17,
        (_, 2) => 17,
        _ => 9,
    };
    let mut info = Info::default();
    if frame.get(36..40) == Some(b"VBRI") {
        info.vbr = true;
        info.bytes = be32(frame, 46);
        info.frames = be32(frame, 50);
        return Some(info);
    }
    let at = 4 + side;
    match frame.get(at..at + 4)? {
        b"Xing" => info.vbr = true,
        b"Info" => {}
        _ => return None,
    }
    let flags = be32(frame, at + 4)?;
    let mut at = at + 8;
    if flags & 1 != 0 {
        info.frames = be32(frame, at);
        at += 4;
    }
    if flags & 2 != 0 {
        info.bytes = be32(frame, at);
        at += 4;
    }
    at += if flags & 4 != 0 { 100 } else { 0 } + if flags & 8 != 0 { 4 } else { 0 };
    if let Some(name) = frame.get(at..at + 9)
        && name.iter().all(|&b| b == 0 || (b' '..0x7F).contains(&b))
    {
        info.library = crate::bits::text(name);
        if !info.library.is_empty()
            && let (Some(first), Some(last)) = (be16(frame, at + 21), be16(frame, at + 22))
        {
            info.delay = u32::from(first >> 4);
            info.padding = u32::from(last & 0xFFF);
        }
    }
    Some(info)
}

pub fn probe(s: &mut Stream, frame: &[u8]) -> Option<()> {
    s.set("Compression_Mode", "Lossy");
    let header = Header::parse(frame).or_else(|| Some(first_frame(frame)?.1))?;
    fill(s, &header);
    Some(())
}

pub fn fill(s: &mut Stream, header: &Header) {
    s.set("Compression_Mode", "Lossy");
    let version = ["1", "2", "2.5"][header.version as usize - 1];
    s.set("Format_Version", version);
    s.set("Format_Profile", format!("Layer {}", header.layer));
    s.set("Channel(s)", header.channels());
    s.set("SamplingRate", header.rate);
    s.set("SamplesPerFrame", header.samples());
    s.set_new("BitRate", header.bit_rate);
    s.set_new("BitRate_Mode", "CBR");
    if header.mode == 1 {
        s.set("Format_Settings_Mode", "Joint stereo");
        let extension = match (header.layer, header.mode_extension) {
            (3, 1) => "Intensity Stereo",
            (3, 2) => "MS Stereo",
            (3, 3) => "Intensity Stereo + MS Stereo",
            _ => "",
        };
        s.set("Format_Settings_ModeExtension", extension);
    } else if header.mode == 2 {
        s.set("Format_Settings_Mode", "Dual mono");
    }
    let emphasis = ["", "50/15ms", "Reserved", "CCITT"][header.emphasis as usize];
    s.set("Format_Settings_Emphasis", emphasis);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_usual_header() {
        let header = Header::parse(&[0xFF, 0xFB, 0x90, 0x64]).unwrap();
        assert_eq!((header.version, header.layer), (1, 3));
        assert_eq!((header.bit_rate, header.rate), (128_000, 44_100));
        assert_eq!(header.len, 417);
        assert!(Header::parse(&[0xFF, 0xFF, 0xFF, 0xFF]).is_none());
    }
}
