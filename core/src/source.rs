//! Reading parts of a file. Nothing here trusts sizes found in the file.

use std::cell::RefCell;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;

const BLOCK: usize = 64 * 1024;
/// No single read is larger than this, whatever a broken file claims.
const MAX_READ: u64 = 256 * 1024 * 1024;

enum Data {
    File(File),
    #[cfg(test)]
    Memory(Vec<u8>),
}

pub struct Source {
    data: Data,
    len: u64,
    /// The last block read: containers are walked in many small steps.
    cache: RefCell<(u64, Vec<u8>)>,
}

impl Source {
    pub fn file(file: File) -> io::Result<Self> {
        let len = file.metadata()?.len();
        Ok(Self::with(Data::File(file), len))
    }

    #[cfg(test)]
    pub fn memory(bytes: Vec<u8>) -> Self {
        let len = bytes.len() as u64;
        Self::with(Data::Memory(bytes), len)
    }

    fn with(data: Data, len: u64) -> Self {
        Self {
            data,
            len,
            cache: RefCell::new((0, Vec::new())),
        }
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    /// Up to `len` bytes: fewer at the end of the file or after a read error.
    pub fn read(&self, offset: u64, len: u64) -> Vec<u8> {
        let len = len.min(self.len.saturating_sub(offset)).min(MAX_READ) as usize;
        if len == 0 {
            return Vec::new();
        }
        #[cfg_attr(
            not(test),
            expect(
                clippy::infallible_destructuring_match,
                reason = "tests have a second case"
            )
        )]
        let file = match &self.data {
            #[cfg(test)]
            Data::Memory(bytes) => {
                let start = offset as usize;
                return bytes[start..start + len].to_vec();
            }
            Data::File(file) => file,
        };
        if len > BLOCK / 4 {
            return read_file(file, offset, len);
        }
        let mut cache = self.cache.borrow_mut();
        let cached = offset >= cache.0 && offset + len as u64 <= cache.0 + cache.1.len() as u64;
        if !cached {
            *cache = (offset, read_file(file, offset, BLOCK));
        }
        let start = (offset - cache.0) as usize;
        let end = (start + len).min(cache.1.len());
        cache.1[start.min(end)..end].to_vec()
    }

    /// Exactly `len` bytes, or nothing.
    pub fn exact(&self, offset: u64, len: u64) -> Option<Vec<u8>> {
        let bytes = self.read(offset, len);
        (bytes.len() as u64 == len).then_some(bytes)
    }
}

fn read_file(file: &File, offset: u64, len: usize) -> Vec<u8> {
    let mut bytes = vec![0; len];
    let mut done = 0;
    while done < len {
        match file.read_at(&mut bytes[done..], offset + done as u64) {
            Ok(0) => break,
            Ok(count) => done += count,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    bytes.truncate(done);
    bytes
}
