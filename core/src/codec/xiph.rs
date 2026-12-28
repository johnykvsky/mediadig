//! Vorbis and Opus headers.

use crate::bits::{le16, le32};
use crate::model::Stream;

pub fn opus(s: &mut Stream, head: &[u8]) -> Option<()> {
    s.set("Compression_Mode", "Lossy");
    // Opus always decodes to 48 kHz, whatever the input was.
    s.set("SamplingRate", 48_000);
    // `dOps` in MP4 is the same without the mark, and big-endian.
    let body = head.strip_prefix(b"OpusHead").unwrap_or(head);
    let channels = u32::from(*body.get(1)?);
    s.set("Channel(s)", channels);
    super::default_layout(s, channels);
    Some(())
}

/// The first of the three headers, or all of them in the way Matroska packs them.
pub fn vorbis(s: &mut Stream, config: &[u8]) -> Option<()> {
    s.set("Compression_Mode", "Lossy");
    let packets = unpack(config);
    let head = packets.first().copied().unwrap_or(config);
    let head = head.strip_prefix(b"\x01vorbis")?;
    let (rate, nominal) = (le32(head, 5)?, le32(head, 13)? as i32);
    s.set("Format_Settings_Floor", 1);
    s.set("Channel(s)", head.get(4)?);
    s.set("SamplingRate", rate);
    let (maximum, minimum) = (le32(head, 9)? as i32, le32(head, 17)? as i32);
    let constant = nominal > 0 && maximum == nominal && minimum == nominal;
    s.set("BitRate_Mode", if constant { "CBR" } else { "VBR" });
    if nominal > 0 {
        s.set_new("BitRate", nominal);
    }
    if let Some(comment) = packets.get(1).and_then(|p| p.strip_prefix(b"\x03vorbis")) {
        let len = le32(comment, 0)? as usize;
        let vendor = crate::bits::text(comment.get(4..4 + len)?);
        s.set_new("Encoded_Library", vendor);
    }
    Some(())
}

/// Splits packets that were put together with their sizes in front, as Xiph does.
fn unpack(bytes: &[u8]) -> Vec<&[u8]> {
    let packets = || {
        let count = usize::from(*bytes.first()?);
        if count > 8 || bytes.get(1..7) == Some(b"vorbis") {
            return None;
        }
        let mut at = 1;
        let mut sizes = Vec::new();
        for _ in 0..count {
            let mut size = 0;
            loop {
                let byte = usize::from(*bytes.get(at)?);
                at += 1;
                size += byte;
                if byte != 255 {
                    break;
                }
            }
            sizes.push(size);
        }
        let mut packets = Vec::new();
        for size in sizes {
            packets.push(bytes.get(at..at + size)?);
            at += size;
        }
        packets.push(bytes.get(at..)?);
        Some(packets)
    };
    packets().unwrap_or_default()
}

/// Samples to skip at the start of an Opus stream.
pub fn pre_skip(head: &[u8]) -> u64 {
    le16(head, 10).unwrap_or(0).into()
}
