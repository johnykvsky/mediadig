//! HEIC and AVIF pictures: MP4 boxes that list "items" instead of tracks.

use super::mp4::{boxes, child};
use crate::bits::{be, be16, be32, text};
use crate::codec::{self, Data, color};
use crate::exif;
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use std::collections::{HashMap, HashSet};

/// Nobody reads a longer list.
const MAX_PICTURES: usize = 100;

#[derive(Default)]
struct Item<'a> {
    id: u32,
    kind: [u8; 4],
    /// Places and sizes of its parts. The first number says where places count from.
    method: u8,
    parts: Vec<(u64, u64)>,
    properties: Vec<(&'a [u8], &'a [u8])>,
}

impl Item<'_> {
    fn size(&self) -> u64 {
        self.parts.iter().fold(0, |sum, p| sum.saturating_add(p.1))
    }

    fn property(&self, name: &[u8; 4]) -> Option<&[u8]> {
        self.properties.iter().find(|p| p.0 == name).map(|p| p.1)
    }
}

/// `body` is the content of the `meta` box at the top of the file.
pub fn parse(source: &Source, report: &mut Report, body: &[u8]) -> Option<()> {
    let body = body.get(4..)?;
    if child(body, &[b"hdlr"])?.get(8..12)? != b"pict" {
        return None;
    }
    let mut items = names(child(body, &[b"iinf"])?)?;
    let _ = places(child(body, &[b"iloc"])?, &mut items);
    let all = boxes(child(body, &[b"iprp", b"ipco"])?);
    let _ = connections(child(body, &[b"iprp", b"ipma"])?, &mut items, &all);
    let main = child(body, &[b"pitm"]).and_then(|b| match b.first()? {
        0 => be16(b, 4).map(u32::from),
        _ => be32(b, 4),
    })?;
    let references = child(body, &[b"iref"]).map(references).unwrap_or_default();

    let general = report.general_mut();
    let brand = general.get("CodecID").unwrap_or_default().to_owned();
    let format = match brand.as_str() {
        "mif1" | "msf1" => "HEIF",
        brand => brand,
    };
    general.set("Format", format);
    general.remove("Format_Profile");
    let extra = child(body, &[b"idat"]).unwrap_or_default();
    // A damaged file can name the same large part thousands of times.
    let content = |item: &Item, mut limit: u64| {
        let mut bytes = Vec::new();
        for (at, len) in &item.parts {
            let len = (*len).min(limit);
            limit -= len;
            if item.method == 1 {
                let end = at.saturating_add(len).min(extra.len() as u64);
                bytes.extend(extra.get(*at as usize..end as usize).unwrap_or_default());
            } else {
                bytes.extend(source.read(*at, len));
            }
            if limit == 0 {
                break;
            }
        }
        bytes
    };

    // The main picture first. The tiles that large pictures are made of are only counted:
    // nobody wants to read about each of the 48 parts of a photo.
    let from = |kind: &[u8; 4]| -> HashSet<u32> {
        let found = references.iter().filter(|r| r.0 == *kind);
        found.map(|r| r.1).collect()
    };
    let (thumbnails, extras) = (from(b"thmb"), from(b"auxl"));
    let mut made_of: HashMap<u32, &[u32]> = HashMap::new();
    let mut parts: HashSet<u32> = HashSet::new();
    for (_, id, to) in references.iter().filter(|r| r.0 == *b"dimg") {
        made_of.insert(*id, to);
        parts.extend(to);
    }
    let first = items.iter().filter(|item| item.id == main);
    let others = items.iter();
    let others = others.filter(|item| item.id != main && !parts.contains(&item.id));
    for item in first.chain(others).take(MAX_PICTURES) {
        let tiles = made_of.get(&item.id).copied().unwrap_or_default();
        let tiles: Vec<&Item> = tiles
            .iter()
            .filter_map(|id| Some(&items[position(&items, *id)?]))
            .collect();
        let coded = tiles.first().copied().unwrap_or(item);
        let format = match &coded.kind {
            b"hvc1" | b"hev1" => "HEVC",
            b"av01" => "AV1",
            b"avc1" => "AVC",
            b"jpeg" => "JPEG",
            _ => continue,
        };
        let mut s = Stream::new(Kind::Image);
        s.set("ID", item.id);
        s.set("CodecID", text(&coded.kind));
        if let Some((_, size)) = item.properties.iter().find(|p| p.0 == b"ispe") {
            s.set("Width", be32(size, 4)?);
            s.set("Height", be32(size, 8)?);
        }
        details(&mut s, item, coded, format, content(coded, 64 * 1024));
        let size = tiles
            .iter()
            .fold(item.size(), |sum, t| sum.saturating_add(t.size()));
        s.set("StreamSize", size);
        if !tiles.is_empty() {
            let count = tiles.len().to_string();
            s.extra_as("Tiles", &count, Some(("Tiles".into(), count.clone())));
        }
        if thumbnails.contains(&item.id) {
            s.set("Type", "Thumbnail");
        } else if extras.contains(&item.id) {
            let kind = item.property(b"auxC").map(|b| text(&b[4.min(b.len())..]));
            let kind = kind.unwrap_or_default();
            let kind = match kind.rsplit(':').next().unwrap_or_default() {
                "1" | "alpha" => "Transparency",
                "2" | "depth" | "disparity" => "Depth",
                "hdrgainmap" => "HDR gain map",
                _ => "Auxiliary",
            };
            s.set("Type", kind);
        }
        report.push(s);
    }
    if let Some(item) = items.iter().find(|i| i.kind == *b"Exif") {
        let bytes = content(item, 1 << 20);
        // The first number says where the data starts.
        let start = 4 + be32(&bytes, 0)? as usize;
        let _ = exif::parse(report, bytes.get(start..)?);
    }
    Some(())
}

fn details(s: &mut Stream, item: &Item, coded: &Item, format: &str, frame: Vec<u8>) {
    // The parsers fill fields that only films have, so they get a film to fill.
    let mut film = Stream::new(Kind::Video);
    film.set("Format", format);
    let mut data = Data::default();
    for (name, body) in &coded.properties {
        match *name {
            b"hvcC" | b"av1C" | b"avcC" => data.config = body.to_vec(),
            b"colr" if body.starts_with(b"nclx") => {
                let codes = [4, 6, 8].map(|at| be16(body, at).map_or(2, u32::from));
                color::description(&mut film, codes, color::From::Container);
                let full = body.get(10).is_some_and(|b| b & 0x80 != 0);
                color::range(&mut film, full, color::From::Container);
            }
            _ => {}
        }
    }
    data.frames.push(frame);
    codec::probe(&mut film, &data);
    for (field, value) in film.fields() {
        let wanted = field.name.starts_with("Format")
            || field.name.starts_with("colour_")
            || field.name.starts_with("transfer_")
            || field.name.starts_with("matrix_")
            || ["ColorSpace", "ChromaSubsampling", "BitDepth"].contains(&field.name);
        // Settings of films, such as the number of reference pictures.
        let wanted = wanted && !field.name.starts_with("Format_Settings");
        if wanted && crate::tables::field(Kind::Image, field.name).is_some() {
            s.set(field.name, value);
        }
    }
    if film.is("ChromaSubsampling", "4:0:0") {
        s.set("ColorSpace", "Y");
        s.remove("ChromaSubsampling");
    } else if film.is("matrix_coefficients", "Identity") {
        s.set("ColorSpace", "RGB");
    }
    // Counted against the clock in the file.
    let angle = item.property(b"irot").and_then(|b| b.first());
    let angle = angle.map_or(0, |b| (360 - u32::from(b & 3) * 90) % 360);
    if angle > 0 {
        s.set("Rotation", format!("{angle}.000"));
    }
}

/// Identifiers and types.
fn names(body: &[u8]) -> Option<Vec<Item<'_>>> {
    let start = if *body.first()? == 0 { 6 } else { 8 };
    let mut items = Vec::new();
    for (_, entry) in boxes(body.get(start..)?).iter().filter(|b| b.0 == b"infe") {
        let (id, at) = match entry.first()? {
            2 => (be16(entry, 4)?.into(), 8),
            3 => (be32(entry, 4)?, 10),
            _ => continue,
        };
        items.push(Item {
            id,
            kind: entry.get(at..at + 4)?.try_into().ok()?,
            ..Item::default()
        });
    }
    items.sort_by_key(|item| item.id);
    Some(items)
}

/// The items are in the order of their numbers.
fn position(items: &[Item], id: u32) -> Option<usize> {
    items.binary_search_by_key(&id, |item| item.id).ok()
}

fn places(body: &[u8], items: &mut [Item]) -> Option<()> {
    let version = *body.first()?;
    let (sizes, more) = (*body.get(4)?, *body.get(5)?);
    let half = |byte: u8| (usize::from(byte >> 4), usize::from(byte & 15));
    let ((offset_size, length_size), (base_size, index_size)) = (half(sizes), half(more));
    let mut at = 6;
    let mut number = |len: usize| {
        at += len;
        be(body, at - len, len)
    };
    let wide = if version < 2 { 2 } else { 4 };
    for _ in 0..number(wide)? {
        let id = number(wide)? as u32;
        let method = if version > 0 {
            number(2)? as u8 & 15
        } else {
            0
        };
        number(2)?;
        let base = number(base_size)?;
        let mut parts = Vec::new();
        for _ in 0..number(2)? {
            if version > 0 {
                number(index_size)?;
            }
            let offset = number(offset_size)?;
            parts.push((base.saturating_add(offset), number(length_size)?));
        }
        if let Some(index) = position(items, id) {
            let item = &mut items[index];
            (item.method, item.parts) = (method, parts);
        }
    }
    Some(())
}

/// Which properties belong to which item.
fn connections<'a>(
    body: &[u8],
    items: &mut [Item<'a>],
    all: &[(&'a [u8], &'a [u8])],
) -> Option<()> {
    let wide = body.get(3)? & 1 != 0;
    let id_size = if *body.first()? == 0 { 2 } else { 4 };
    let mut at = 8;
    for _ in 0..be32(body, 4)? {
        let id = be(body, at, id_size)? as u32;
        let count = *body.get(at + id_size)?;
        at += id_size + 1;
        let mut properties = Vec::new();
        for _ in 0..count {
            let index = match wide {
                true => be16(body, at)? & 0x7FFF,
                false => u16::from(body.get(at)? & 0x7F),
            };
            at += if wide { 2 } else { 1 };
            let index = usize::from(index).wrapping_sub(1);
            properties.extend(all.get(index).copied());
        }
        if let Some(index) = position(items, id) {
            let item = &mut items[index];
            item.properties = properties;
        }
    }
    Some(())
}

/// Kind of the connection, from which item, and to which.
fn references(body: &[u8]) -> Vec<([u8; 4], u32, Vec<u32>)> {
    let size = if body.first() == Some(&0) { 2 } else { 4 };
    let one = |(name, body): &(&[u8], &[u8])| {
        let from = be(body, 0, size)? as u32;
        let count = usize::from(be16(body, size)?);
        let to = |index| be(body, size + 2 + index * size, size).map(|id| id as u32);
        let to: Option<Vec<u32>> = (0..count).map(to).collect();
        Some(((*name).try_into().ok()?, from, to?))
    };
    let found = boxes(body.get(4..).unwrap_or_default());
    found.iter().filter_map(one).collect()
}
