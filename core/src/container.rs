//! Finds out what a file is and calls the parser for it.

mod asf;
mod flv;
mod heif;
mod lossless;
mod mkv;
mod mp4;
mod ogg;
mod ps;
mod raw;
mod riff;
mod sacd;
mod ts;

use crate::model::Report;
use crate::source::Source;
use crate::{image, subtitle, tags};

pub fn parse(source: &Source, report: &mut Report) {
    let head = source.read(0, 64 * 1024);
    // Parsers stop where the data ends or makes no sense, and keep what they found.
    let _ = match &head[..] {
        [0x1A, 0x45, 0xDF, 0xA3, ..] => mkv::parse(source, report),
        [_, _, _, _, b'f' | b'm' | b'w' | b's' | b'p', ..] if mp4::recognise(&head) => {
            mp4::parse(source, report)
        }
        [b'R', b'I', b'F', b'F', ..] | [b'R', b'F', b'6', b'4', ..] => {
            if head.get(8..12) == Some(b"WEBP") {
                image::webp(source, report)
            } else {
                riff::parse(source, report)
            }
        }
        [b'D', b'S', b'D', b' ', ..] => lossless::dsf(source, report),
        [b'F', b'R', b'M', b'8', ..] if head.get(12..16) == Some(b"DSD ") => {
            lossless::dff(source, report)
        }
        [b'F', b'L', b'V', 1, ..] => flv::parse(source, report),
        head if asf::recognise(head) => asf::parse(source, report),
        head if ps::recognise(head) => ps::parse(source, report),
        [b'O', b'g', b'g', b'S', ..] => ogg::parse(source, report),
        [0xFF, 0xD8, 0xFF, ..] | [0x89, b'P', b'N', b'G', ..] | [b'G', b'I', b'F', b'8', ..] => {
            image::parse(source, report)
        }
        [b'P', b'G', ..] if subtitle::pgs(source, report).is_some() => Some(()),
        head => {
            let start = tags::id3v2_size(head);
            if let Some(layout) = ts::recognise(head) {
                ts::parse(source, report, layout)
            } else if sacd::parse(source, report)
                .or_else(|| subtitle::text(source, report))
                .is_some()
            {
                Some(())
            } else {
                raw::parse(source, report, start)
            }
        }
    };
}
