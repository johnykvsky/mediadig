//! Numbers from bytes and bits. Every function returns `None` past the end.

pub fn be(bytes: &[u8], at: usize, len: usize) -> Option<u64> {
    let part = bytes.get(at..at.checked_add(len)?)?;
    Some(part.iter().fold(0, |sum, &b| sum << 8 | u64::from(b)))
}

pub fn le(bytes: &[u8], at: usize, len: usize) -> Option<u64> {
    let part = bytes.get(at..at.checked_add(len)?)?;
    Some(part.iter().rev().fold(0, |sum, &b| sum << 8 | u64::from(b)))
}

pub fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    be(bytes, at, 2).map(|v| v as u16)
}

pub fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    be(bytes, at, 4).map(|v| v as u32)
}

pub fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    le(bytes, at, 2).map(|v| v as u16)
}

pub fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    le(bytes, at, 4).map(|v| v as u32)
}

/// Where `needle` starts in `bytes`.
pub fn find(bytes: &[u8], needle: &[u8]) -> Option<usize> {
    bytes.windows(needle.len()).position(|w| w == needle)
}

/// Text without padding and control characters at its ends.
pub fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let bytes = &bytes[..end];
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => latin1(bytes),
    };
    text.trim().to_owned()
}

pub fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

pub struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    pub fn u(&mut self, count: usize) -> Option<u32> {
        self.u64(count).map(|v| v as u32)
    }

    pub fn u64(&mut self, count: usize) -> Option<u64> {
        if count > self.left() {
            return None;
        }
        let mut value = 0;
        for at in self.at..self.at + count {
            value = value << 1 | u64::from(self.bytes[at / 8] >> (7 - at % 8) & 1);
        }
        self.at += count;
        Some(value)
    }

    pub fn flag(&mut self) -> Option<bool> {
        self.u(1).map(|v| v == 1)
    }

    pub fn skip(&mut self, count: usize) -> Option<()> {
        if count > self.left() {
            return None;
        }
        self.at += count;
        Some(())
    }

    /// Exp-Golomb code, unsigned.
    pub fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some(((1u64 << zeros) - 1 + self.u64(zeros)?) as u32)
    }

    /// Exp-Golomb code, signed.
    pub fn se(&mut self) -> Option<i32> {
        let code = i64::from(self.ue()?);
        Some(if code % 2 == 1 {
            code / 2 + 1
        } else {
            -(code / 2)
        } as i32)
    }

    pub fn left(&self) -> usize {
        (self.bytes.len() * 8).saturating_sub(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exp_golomb_codes() {
        // 1 | 010 | 011 | 00100
        let bytes = [0b1010_0110, 0b0100_0000];
        let mut bits = Bits::new(&bytes);
        assert_eq!([0, 1, 2, 3].map(Some), [(); 4].map(|()| bits.ue()));
        let mut bits = Bits::new(&bytes);
        assert_eq!([0, 1, -1, 2].map(Some), [(); 4].map(|()| bits.se()));
    }

    #[test]
    fn nothing_is_read_past_the_end() {
        let mut bits = Bits::new(&[0xFF]);
        assert_eq!(bits.u(9), None);
        assert_eq!(bits.u(8), Some(255));
        assert_eq!(bits.ue(), None);
        assert_eq!(be32(&[1, 2, 3], 0), None);
        assert_eq!(be32(&[1, 2, 3], usize::MAX), None);
    }
}
