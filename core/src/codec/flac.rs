//! The setup blocks of FLAC.

use crate::bits::Bits;
use crate::model::Stream;

/// `config` starts at the first metadata block, with or without the "fLaC" mark.
pub fn probe(s: &mut Stream, config: &[u8]) -> Option<()> {
    s.set("Compression_Mode", "Lossless");
    s.set_new("BitRate_Mode", "VBR");
    let mut rest = config.strip_prefix(b"fLaC").unwrap_or(config);
    while let Some(&head) = rest.first() {
        let len = crate::bits::be(rest, 1, 3)? as usize;
        let body = rest.get(4..4 + len)?;
        match head & 0x7F {
            0 => {
                stream_info(s, body)?;
            }
            4 => {
                let vendor = crate::bits::le32(body, 0)? as usize;
                let vendor = crate::bits::text(body.get(4..4 + vendor)?);
                s.set_new("Encoded_Library", vendor);
            }
            _ => {}
        }
        rest = &rest[4 + len..];
    }
    Some(())
}

/// Returns the number of samples.
pub fn stream_info(s: &mut Stream, body: &[u8]) -> Option<u64> {
    let mut b = Bits::new(body);
    b.skip(80)?;
    let rate = b.u(20)?;
    let channels = b.u(3)? + 1;
    let depth = b.u(5)? + 1;
    let samples = b.u64(36)?;
    if rate == 0 {
        return None;
    }
    s.set("SamplingRate", rate);
    s.set("Channel(s)", channels);
    s.set("BitDepth", depth);
    super::default_layout(s, channels);
    let sum = body.get(18..34)?;
    if sum.iter().any(|&b| b != 0) {
        let sum: String = sum.iter().map(|b| format!("{b:02X}")).collect();
        let shown = ("MD5 of the unencoded content".to_owned(), sum.clone());
        s.extra_as("MD5_Unencoded", &sum, Some(shown));
    }
    Some(samples)
}
