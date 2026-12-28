//! MP4, MOV, M4A and other files made of boxes.

use crate::bits::{Bits, be, be16, be32, text};
use crate::codec::{self, Data, color};
use crate::format;
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use crate::{tables, tags};

type Box<'a> = (&'a [u8], &'a [u8]);

pub fn recognise(head: &[u8]) -> bool {
    const NAMES: [&[u8; 4]; 9] = [
        b"ftyp", b"moov", b"mdat", b"wide", b"skip", b"free", b"pnot", b"moof", b"styp",
    ];
    head.get(4..8)
        .is_some_and(|n| NAMES.iter().any(|k| *k == n))
}

/// The boxes in `bytes`: name and content.
pub(super) fn boxes(bytes: &[u8]) -> Vec<Box<'_>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let (Some(size), Some(name)) = (be32(bytes, at), bytes.get(at + 4..at + 8)) {
        let (start, size) = match size {
            0 => (at + 8, bytes.len() - at),
            1 => match be(bytes, at + 8, 8) {
                Some(size) => (at + 16, size as usize),
                None => break,
            },
            size => (at + 8, size as usize),
        };
        let Some(end) = at.checked_add(size).filter(|end| *end >= start) else {
            break;
        };
        let end = end.min(bytes.len());
        found.push((name, bytes.get(start..end).unwrap_or_default()));
        at = end;
    }
    found
}

pub(super) fn child<'a>(bytes: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(bytes, |bytes, name| {
        let found = boxes(bytes).into_iter().find(|b| b.0 == *name);
        found.map(|b| b.1)
    })
}

#[derive(Default)]
struct Track {
    id: u32,
    handler: [u8; 4],
    enabled: bool,
    group: u16,
    rotation: Option<u32>,
    timescale: u32,
    /// Of the whole track in units of its time scale.
    length: u64,
    /// Length and start of the part that is played, in units of the movie and the track.
    edit: Option<(u64, i64)>,
    language: String,
    created: u64,
    entry: Vec<u8>,
    /// How many frames, and how long each lasts.
    times: Vec<(u32, u32)>,
    sizes: Vec<u32>,
    chunks: Vec<u64>,
    /// First chunk and frames in each chunk from there on.
    runs: Vec<(u32, u32)>,
    /// Places of the first frames in fragments.
    places: Vec<(u64, u32)>,
    chapters: Vec<u32>,
    default: [u32; 2],
}

impl Track {
    /// Places and sizes of the first `limit` frames.
    fn first_frames(&self, limit: usize) -> Vec<(u64, u32)> {
        if self.chunks.is_empty() {
            return self.places.iter().take(limit).copied().collect();
        }
        let mut places = Vec::new();
        let mut run = 0;
        for (chunk, &offset) in (1..).zip(&self.chunks) {
            while self.runs.get(run + 1).is_some_and(|r| r.0 <= chunk) {
                run += 1;
            }
            let mut at = offset;
            for _ in 0..self.runs.get(run).map_or(0, |r| r.1) {
                let Some(&size) = self.sizes.get(places.len()) else {
                    return places;
                };
                if places.len() >= limit {
                    return places;
                }
                places.push((at, size));
                at = at.saturating_add(size.into());
            }
        }
        places
    }

    fn total(&self) -> u64 {
        self.sizes.iter().map(|&s| u64::from(s)).sum()
    }
}

struct Movie {
    timescale: u32,
    length: u64,
    created: u64,
}

/// Real files have about five. A damaged size would make a list of the whole file.
const MAX_BRANDS: usize = 64;

pub fn parse(source: &Source, report: &mut Report) -> Option<()> {
    report.general_mut().set("Format", "MPEG-4");
    let mut at = 0;
    let (mut data_start, mut data_end, mut moov_at) = (None, 0, None);
    let mut moov = Vec::new();
    let mut pictures = None;
    let mut fragments = Vec::new();
    while let Some(head) = source.exact(at, 8) {
        let size = match be32(&head, 0)? {
            0 => source.len() - at,
            1 => be(&source.exact(at + 8, 8)?, 0, 8)?,
            size => size.into(),
        };
        if size < 8 {
            break;
        }
        let end = at.saturating_add(size);
        match &head[4..] {
            b"ftyp" => brands(report, &source.read(at + 8, size - 8)),
            b"moov" if moov_at.is_none() => {
                moov_at = Some(at);
                moov = source.read(at + 8, size - 8);
            }
            b"meta" if pictures.is_none() => {
                pictures = Some(source.read(at + 8, size - 8));
            }
            b"moof" => {
                data_start.get_or_insert(at);
                fragments.push((at, source.read(at + 8, size - 8)));
            }
            b"mdat" => {
                data_start.get_or_insert(at);
                data_end = end.min(source.len());
            }
            _ => {}
        }
        at = end;
    }
    let general = report.general_mut();
    if !general.has("CodecID") {
        // Old QuickTime files have no list of brands.
        general.set("Format_Profile", "QuickTime");
    }
    if let Some(start) = data_start {
        general.set("HeaderSize", start);
        general.set("DataSize", data_end.saturating_sub(start));
        general.set("FooterSize", source.len() - data_end.max(start));
        let early = moov_at.is_some_and(|at| at < start);
        general.set("IsStreamable", if early { "Yes" } else { "No" });
    }

    if let Some(body) = pictures {
        let _ = super::heif::parse(source, report, &body);
        if moov.is_empty() {
            return Some(());
        }
    }

    let mut tracks = Vec::new();
    let mut movie = Movie {
        timescale: 1000,
        length: 0,
        created: 0,
    };
    let parts = boxes(&moov);
    for (name, body) in &parts {
        match *name {
            b"mvhd" => {
                let (created, timescale, length) = times(body)?;
                movie = Movie {
                    timescale,
                    length,
                    created,
                };
            }
            b"trak" => tracks.extend(track(body)),
            _ => {}
        }
    }
    if let Some(extends) = child(&moov, &[b"mvex"]) {
        for (_, body) in boxes(extends).iter().filter(|b| b.0 == b"trex") {
            let id = be32(body, 4)?;
            if let Some(track) = tracks.iter_mut().find(|t| t.id == id) {
                track.default = [be32(body, 12)?, be32(body, 16)?];
            }
        }
    }
    let fragmented = !fragments.is_empty();
    for (at, body) in fragments {
        for (_, body) in boxes(&body).iter().filter(|b| b.0 == b"traf") {
            let _ = fragment(&mut tracks, at, body);
        }
    }

    let general = report.general_mut();
    general.set("Encoded_Date", mac_date(movie.created));
    if movie.timescale > 0 && movie.length > 0 && !fragmented {
        let ms = movie.length as f64 * 1000.0 / f64::from(movie.timescale);
        general.set("Duration", format!("{ms:.0}"));
    }
    for (order, track) in tracks.iter().enumerate() {
        let _ = add_track(source, report, track, order, &movie, &tracks);
    }
    for (name, body) in &parts {
        match *name {
            b"udta" => user_data(report, body),
            b"meta" => metadata(report, body),
            _ => {}
        }
    }
    let general = report.general_mut();
    let audio_only = general
        .get("Format_Profile")
        .is_some_and(|p| p.starts_with("Apple audio"));
    if audio_only {
        tags::title_is_track(general);
    } else if let Some(title) = general.get("Title").map(str::to_owned) {
        general.set("Movie", title);
    }
    Some(())
}

fn brands(report: &mut Report, body: &[u8]) {
    let general = report.general_mut();
    let name = |at: usize| {
        let bytes = body.get(at..at + 4)?;
        Some(crate::bits::latin1(bytes))
    };
    let Some(major) = name(0) else { return };
    let mut all: Vec<String> = Vec::new();
    for brand in (8..body.len()).step_by(4).take(MAX_BRANDS).filter_map(name) {
        if !all.contains(&brand) && !brand.starts_with('\0') {
            all.push(brand);
        }
    }
    if !all.contains(&major) {
        all.insert(0, major.clone());
    }
    let profile = match major.as_str() {
        "qt  " => "QuickTime",
        "M4A " | "M4B " => "Apple audio with iTunes info",
        "M4V " | "M4VH" | "M4VP" => "Apple TV",
        "3gp4" | "3gp5" | "3gp6" | "3gp7" | "3g2a" | "3g2b" => "3GPP Media",
        "mp41" => "Base Media / Version 1",
        "mp42" => "Base Media / Version 2",
        "dash" => "Digital Media Project",
        _ => "Base Media",
    };
    general.set("Format_Profile", profile);
    if major == "qt  "
        && let Some(version) = be32(body, 4)
    {
        let version = format!("{:04x}.{:02x}", version >> 16, version >> 8 & 0xFF);
        general.set("CodecID_Version", version);
    }
    general.set("CodecID", major);
    general.set("CodecID_Compatible", all.join("/"));
}

/// Seconds since 1904 as text; nothing for files without a date.
fn mac_date(seconds: u64) -> String {
    const TO_1970: i64 = 2_082_844_800;
    match i64::try_from(seconds) {
        // Some programs count from 1970.
        Ok(s) if s > 0 && s < TO_1970 => format::date(s),
        Ok(s) if (TO_1970..TO_1970 * 4).contains(&s) => format::date(s - TO_1970),
        _ => String::new(),
    }
}

/// Creation date, time scale and length, as `mvhd` and `mdhd` have them.
fn times(body: &[u8]) -> Option<(u64, u32, u64)> {
    let (created, scale, length) = match body.first()? {
        1 => (be(body, 4, 8)?, be32(body, 20)?, be(body, 24, 8)?),
        _ => (be(body, 4, 4)?, be32(body, 12)?, be(body, 16, 4)?),
    };
    let unknown = length == u64::MAX || length == u64::from(u32::MAX);
    Some((created, scale, if unknown { 0 } else { length }))
}

/// Tables of numbers behind a version and a count.
fn table<const N: usize>(body: &[u8]) -> Vec<[u32; N]> {
    let count = be32(body, 4).unwrap_or(0) as usize;
    let rows = body.get(8..).unwrap_or_default().chunks_exact(N * 4);
    rows.take(count)
        .map(|row| std::array::from_fn(|i| be32(row, i * 4).unwrap_or(0)))
        .collect()
}

fn track(body: &[u8]) -> Option<Track> {
    let mut t = Track::default();
    let head = child(body, &[b"tkhd"])?;
    t.enabled = head.get(3)? & 1 != 0;
    let wide = *head.first()? == 1;
    t.id = be32(head, if wide { 20 } else { 12 })?;
    let rest = head.get(if wide { 36 } else { 24 }..)?;
    t.group = be16(rest, 10)?;
    if let (Some(a), Some(b)) = (be32(rest, 16), be32(rest, 20)) {
        let angle = f64::from(b as i32).atan2(f64::from(a as i32)).to_degrees();
        t.rotation = Some(angle.round().rem_euclid(360.0) as u32);
    }
    let media = child(body, &[b"mdia"])?;
    let head = child(media, &[b"mdhd"])?;
    (t.created, t.timescale, t.length) = times(head)?;
    let code = be16(head, if head[0] == 1 { 32 } else { 20 })?;
    if (0x400..0x7FFF).contains(&code) {
        let letter = |shift: u16| char::from((code >> shift & 31) as u8 + 0x60);
        t.language = tables::language_code(
            &[letter(10), letter(5), letter(0)]
                .iter()
                .collect::<String>(),
        );
    }
    // Old QuickTime files have numbers instead.
    const MAC: [&str; 12] = [
        "en", "fr", "de", "it", "nl", "sv", "es", "da", "pt", "no", "he", "ja",
    ];
    if let Some(name) = MAC.get(usize::from(code)) {
        t.language = (*name).to_owned();
    }
    if let Some(name) = child(media, &[b"elng"]).and_then(|b| b.get(4..)) {
        t.language = text(name);
    }
    t.handler = child(media, &[b"hdlr"])?.get(8..12)?.try_into().ok()?;
    let tables = child(media, &[b"minf", b"stbl"])?;
    for (name, body) in boxes(tables) {
        match name {
            b"stsd" => t.entry = body.get(8..).unwrap_or_default().to_vec(),
            b"stts" => t.times = table::<2>(body).iter().map(|r| (r[0], r[1])).collect(),
            b"stsz" => {
                let (size, count) = (be32(body, 4)?, be32(body, 8)?);
                t.sizes = if size > 0 {
                    // A broken count must not fill the memory.
                    vec![size; count.min(50_000_000) as usize]
                } else {
                    let rows = body[12..].as_chunks::<4>().0;
                    let sizes = rows.iter().take(count as usize);
                    sizes.map(|&row| u32::from_be_bytes(row)).collect()
                };
            }
            b"stsc" => t.runs = table::<3>(body).iter().map(|r| (r[0], r[1])).collect(),
            b"stco" => t.chunks = table::<1>(body).iter().map(|r| r[0].into()).collect(),
            b"co64" => {
                let rows = table::<2>(body);
                t.chunks = rows
                    .iter()
                    .map(|r| u64::from(r[0]) << 32 | u64::from(r[1]))
                    .collect();
            }
            _ => {}
        }
    }
    if let Some(list) = child(body, &[b"edts", b"elst"]) {
        let wide = *list.first()? == 1;
        let (row, half) = if wide { (20, 8) } else { (12, 4) };
        let mut length = 0u64;
        let mut start = None;
        for row in list.get(8..)?.chunks_exact(row) {
            let media = match wide {
                true => be(row, 8, 8)? as i64,
                false => i64::from(be32(row, 4)? as i32),
            };
            if media >= 0 {
                length = length.saturating_add(be(row, 0, half)?);
                start.get_or_insert(media);
            }
        }
        t.edit = start.filter(|_| length > 0).map(|start| (length, start));
    }
    if let Some(list) = child(body, &[b"tref", b"chap"]) {
        let ids = list.as_chunks::<4>().0;
        t.chapters = ids.iter().map(|&id| u32::from_be_bytes(id)).collect();
    }
    Some(t)
}

/// Frames in one `traf` box of the fragment at `moof`.
fn fragment(tracks: &mut [Track], moof: u64, body: &[u8]) -> Option<()> {
    let head = child(body, &[b"tfhd"])?;
    let flags = be32(head, 0)?;
    let id = be32(head, 4)?;
    let track = tracks.iter_mut().find(|t| t.id == id)?;
    let mut at = 8;
    let mut next = |bit: u32, len: usize| {
        if flags & bit == 0 {
            return None;
        }
        at += len;
        be(head, at - len, len)
    };
    let base = next(1, 8).unwrap_or(moof);
    next(2, 4);
    let length = next(8, 4).map_or(track.default[0], |v| v as u32);
    let size = next(16, 4).map_or(track.default[1], |v| v as u32);
    for (_, run) in boxes(body).iter().filter(|b| b.0 == b"trun") {
        let flags = be32(run, 0)?;
        let count = be32(run, 4)?;
        let mut at = 8;
        let mut place = base;
        if flags & 1 != 0 {
            place = base.saturating_add_signed(i64::from(be32(run, at)? as i32));
            at += 4;
        }
        if flags & 4 != 0 {
            at += 4;
        }
        // Without a table all frames are alike, and the count alone cannot be trusted.
        for _ in 0..count.min(1_000_000) {
            let mut next = |bit: u32| {
                if flags & bit == 0 {
                    return Some(None);
                }
                at += 4;
                be32(run, at - 4).map(Some)
            };
            let length = next(0x100)?.unwrap_or(length);
            let size = next(0x200)?.unwrap_or(size);
            next(0x400)?;
            next(0x800)?;
            match track.times.last_mut() {
                Some(last) if last.1 == length => last.0 = last.0.saturating_add(1),
                _ => track.times.push((1, length)),
            }
            track.sizes.push(size);
            if track.places.len() < 100 {
                track.places.push((place, size));
            }
            place = place.saturating_add(size.into());
        }
    }
    let total = |t: &(u32, u32)| u64::from(t.0) * u64::from(t.1);
    track.length = track.times.iter().map(total).sum();
    track.edit = None;
    Some(())
}

fn add_track(
    source: &Source,
    report: &mut Report,
    t: &Track,
    order: usize,
    movie: &Movie,
    all: &[Track],
) -> Option<()> {
    let users: Vec<String> = all
        .iter()
        .filter(|other| other.chapters.contains(&t.id))
        .map(|other| other.id.to_string())
        .collect();
    let entries = boxes(&t.entry);
    let (code, entry) = entries.first().copied().unwrap_or_default();
    let id = crate::bits::latin1(code).trim().to_owned();
    let kind = match &t.handler {
        b"vide" => Kind::Video,
        b"soun" => Kind::Audio,
        _ if !users.is_empty() => Kind::Menu,
        b"text" | b"sbtl" | b"subt" | b"subp" | b"clcp" => Kind::Text,
        // Time codes, hints and metadata.
        _ => return None,
    };
    // Pictures of a chapter list or a cover, not a film.
    if kind == Kind::Video && !users.is_empty() {
        return None;
    }
    let mut s = Stream::new(kind);
    s.set("StreamOrder", order);
    s.set("ID", t.id);
    if t.timescale > 0 && t.length > 0 {
        let whole = t.length as f64 * 1000.0 / f64::from(t.timescale);
        let played = t.edit.filter(|_| movie.timescale > 0);
        let played = played.map(|(len, _)| len as f64 * 1000.0 / f64::from(movie.timescale));
        // An edit can only shorten the track here; a longer one repeats or slows it down.
        let played = played.filter(|ms| *ms < whole && kind == Kind::Audio);
        s.set("Duration", format!("{:.0}", played.unwrap_or(whole)));
        if played.is_some_and(|ms| whole - ms >= 1.0) {
            s.set("Source_Duration", format!("{whole:.0}"));
        }
    }
    s.set("Language", &t.language);
    if kind != Kind::Menu {
        s.set("Encoded_Date", mac_date(t.created));
    }
    if t.group != 0 && kind != Kind::Menu {
        s.set("Default", if t.enabled { "Yes" } else { "No" });
        s.set("AlternateGroup", t.group);
    }
    let codec = tables::codec("Mpeg4", kind, &id);
    let format = match id.as_str() {
        "tx3g" | "text" => "Timed Text",
        "wvtt" => "WebVTT",
        "stpp" => "TTML",
        "alac" => "ALAC",
        "Opus" => "Opus",
        "fLaC" => "FLAC",
        "ec-3" => "E-AC-3",
        "ac-3" => "AC-3",
        "vp08" => "VP8",
        "vp09" => "VP9",
        "ipcm" | "fpcm" => "PCM",
        "dvh1" | "dvhe" => "HEVC",
        "dvav" | "dva1" => "AVC",
        "dav1" => "AV1",
        "dtsc" | "dtsh" | "dtsl" | "dtse" | "dtsx" => "DTS",
        id => codec.map_or(id, |c| c.format),
    };
    s.set("Format", format);
    s.set("CodecID", &id);
    if let Some(codec) = codec {
        s.set("CodecID/Info", codec.info);
        s.set("CodecID/Hint", codec.hint);
    }

    match kind {
        Kind::Video => video(source, &mut s, t, entry),
        Kind::Audio => audio(source, &mut s, t, entry),
        Kind::Text => {
            if t.handler == *b"sbtl" {
                s.set("MuxingMode", "sbtl");
            }
            s.set("StreamSize", t.total());
            // Pauses are empty frames with only their length.
            let shown = t.sizes.iter().filter(|size| **size > 2).count();
            s.set("Events_Total", shown);
            s.set("Forced", "No");
        }
        _ => {
            let shown = (" For".to_owned(), users.join(","));
            s.extra_as("Menu_For", &users.join(","), Some(shown));
            chapter_track(source, &mut s, t);
        }
    }
    if !t.chapters.is_empty() {
        let ids: Vec<String> = t.chapters.iter().map(u32::to_string).collect();
        s.extra("Menus", ids.join(","));
    }
    report.push(s);
    Some(())
}

fn chapter_track(source: &Source, s: &mut Stream, t: &Track) {
    let lengths = t.times.iter();
    let lengths = lengths.flat_map(|&(count, length)| (0..count).map(move |_| length));
    let mut now = 0u64;
    for ((place, size), length) in t.first_frames(10_000).into_iter().zip(lengths) {
        let frame = source.read(place, size.min(4096).into());
        let len = be16(&frame, 0).unwrap_or(0).into();
        let name = frame.get(2..).unwrap_or_default();
        let name = text(&name[..name.len().min(len)]);
        let ms = now as f64 * 1000.0 / f64::from(t.timescale.max(1));
        s.extra(&format::clock(ms), name);
        now += u64::from(length);
    }
}

fn frames(source: &Source, t: &Track, format: &str) -> Vec<Vec<u8>> {
    let limit = if format == "MPEG Video" { 40 } else { 8 };
    let places = t.first_frames(limit).into_iter();
    places
        .map(|(at, size)| source.read(at, size.min(4 << 20).into()))
        .collect()
}

fn video(source: &Source, s: &mut Stream, t: &Track, entry: &[u8]) {
    let mut data = Data::default();
    if let (Some(width), Some(height)) = (be16(entry, 24), be16(entry, 26))
        && width > 0
        && height > 0
    {
        s.set("Width", width);
        s.set("Height", height);
    }
    if let Some(rotation) = t.rotation {
        s.set("Rotation", format!("{rotation}.000"));
    }
    let count = t.sizes.len();
    if count > 0 {
        s.set("FrameCount", count);
        s.set("StreamSize", t.total());
    }
    frame_rate(s, t);
    let mut dolby = None;
    for (name, body) in boxes(entry.get(78..).unwrap_or_default()) {
        match name {
            b"avcC" | b"hvcC" | b"av1C" => {
                s.extra_as(
                    "CodecConfigurationBox",
                    &text(name),
                    Some(("Codec configuration box".to_owned(), text(name))),
                );
                data.config = body.to_vec();
            }
            b"esds" => {
                if let Some(setup) = es_descriptor(body) {
                    s.set("CodecID", format!("mp4v-{:02X}", setup.object));
                    match setup.object {
                        0x60..=0x65 | 0x6A => s.set("Format", "MPEG Video"),
                        0x6C => s.set("Format", "JPEG"),
                        _ => {}
                    }
                    data.config = setup.config.to_vec();
                }
            }
            b"pasp" => {
                if let (Some(x), Some(y)) = (be32(body, 0), be32(body, 4))
                    && x > 0
                    && y > 0
                {
                    let ratio = f64::from(x) / f64::from(y);
                    s.set("PixelAspectRatio", format!("{ratio:.3}"));
                }
            }
            b"colr" => {
                let codes = [4, 6, 8].map(|at| be16(body, at).map(u32::from));
                if let [Some(p), Some(t), Some(m)] = codes
                    && matches!(body.get(..4), Some(b"nclx" | b"nclc"))
                {
                    color::description(s, [p, t, m], color::From::Container);
                    if body.starts_with(b"nclx") {
                        let full = body.get(10).is_some_and(|b| b & 0x80 != 0);
                        color::range(s, full, color::From::Container);
                    }
                }
            }
            b"mdcv" => {
                let _ = color::mastering_bytes(s, body, color::From::Container);
            }
            b"clli" => {
                if let (Some(max), Some(average)) = (be16(body, 0), be16(body, 2)) {
                    let from = color::From::Container;
                    color::light_level(s, max.into(), average.into(), from);
                }
            }
            b"dvcC" | b"dvvC" | b"dvwC" => dolby = Some(body),
            _ => {}
        }
    }
    let format = s.get("Format").unwrap_or_default().to_owned();
    data.frames = frames(source, t, &format);
    codec::probe(s, &data);
    if let Some(body) = dolby {
        let _ = color::dolby_vision(s, body);
    }
    if format == "ProRes" {
        s.set("Compression_Mode", "Lossy");
        s.set("ColorSpace", "YUV");
        let chroma = if s.is("CodecID", "ap4h") || s.is("CodecID", "ap4x") {
            "4:4:4"
        } else {
            "4:2:2"
        };
        s.set("ChromaSubsampling", chroma);
        let profile = match s.get("CodecID").unwrap_or_default() {
            "apco" => "422 Proxy",
            "apcs" => "422 LT",
            "apcn" => "422",
            "apch" => "422 HQ",
            "ap4h" => "4444",
            "ap4x" => "4444 XQ",
            _ => "",
        };
        s.set("Format_Profile", profile);
    }
    // The encoder's name, with its length in front.
    if let Some(name) = entry.get(42..74) {
        let len = usize::from(name[0]).min(31);
        let name = text(&name[1..=len]);
        if name.starts_with("Lav") && !s.has("Encoded_Library") {
            s.set("Encoded_Library", name);
        }
    }
}

fn frame_rate(s: &mut Stream, t: &Track) {
    // The last frame often has a length of its own.
    let mut times = t.times.clone();
    if times.len() == 2 && times[1].0 == 1 {
        times.pop();
    }
    let lengths = || times.iter().map(|t| t.1).filter(|l| *l > 0);
    let (Some(shortest), Some(longest)) = (lengths().min(), lengths().max()) else {
        return;
    };
    let scale = f64::from(t.timescale);
    // Rates such as 23.976 can only be written with lengths that differ by one.
    let constant = longest - shortest <= 1 && (longest == shortest || shortest > 10);
    s.set("FrameRate_Mode", if constant { "CFR" } else { "VFR" });
    if longest == shortest {
        codec::avc::set_rate(s, t.timescale.into(), longest.into());
        return;
    }
    if t.length > 0 {
        let rate = t.sizes.len() as f64 * scale / t.length as f64;
        s.set("FrameRate", format!("{rate:.3}"));
    }
    if !constant {
        let limit = |length: u32| format!("{:.3}", scale / f64::from(length));
        s.set("FrameRate_Minimum", limit(longest));
        s.set("FrameRate_Maximum", limit(shortest));
    }
}

struct Setup<'a> {
    object: u8,
    maximum: u32,
    average: u32,
    config: &'a [u8],
}

/// Finds the decoder setup in an `esds` box.
fn es_descriptor(body: &[u8]) -> Option<Setup<'_>> {
    // Tag and size, which takes one to four bytes.
    fn open(bytes: &[u8]) -> Option<(u8, &[u8])> {
        let mut size = 0;
        for at in 1..=4 {
            let byte = *bytes.get(at)?;
            size = size << 7 | usize::from(byte & 0x7F);
            if byte & 0x80 == 0 {
                let rest = &bytes[at + 1..];
                return Some((bytes[0], &rest[..size.min(rest.len())]));
            }
        }
        None
    }
    let (3, stream) = open(body.get(4..)?)? else {
        return None;
    };
    let flags = *stream.get(2)?;
    let mut at = 3;
    at += if flags & 0x80 != 0 { 2 } else { 0 };
    at += if flags & 0x40 != 0 {
        usize::from(*stream.get(at)?) + 1
    } else {
        0
    };
    at += if flags & 0x20 != 0 { 2 } else { 0 };
    let (4, decoder) = open(stream.get(at..)?)? else {
        return None;
    };
    let config = decoder
        .get(13..)
        .and_then(open)
        .filter(|(tag, _)| *tag == 5);
    Some(Setup {
        object: *decoder.first()?,
        maximum: be32(decoder, 5)?,
        average: be32(decoder, 9)?,
        config: config.map_or(&[], |(_, config)| config),
    })
}

fn audio(source: &Source, s: &mut Stream, t: &Track, entry: &[u8]) {
    let mut data = Data::default();
    let version = be16(entry, 8).unwrap_or(0);
    let (mut channels, mut depth) = (be16(entry, 16).map(u32::from), be16(entry, 18));
    let mut rate = be32(entry, 24).map(|r| r >> 16);
    let mut start = 28;
    let mut little = None;
    match version {
        1 => start += 16,
        2 => {
            start += 36;
            let bits = be(entry, 32, 8).unwrap_or(0);
            rate = Some(f64::from_bits(bits) as u32);
            channels = be32(entry, 40);
            depth = be32(entry, 48).map(|d| d as u16);
            little = be32(entry, 52).map(|flags| flags & 2 == 0);
        }
        _ => {}
    }
    if let Some(rate) = rate.filter(|r| *r > 0) {
        s.set("SamplingRate", rate);
    }
    if let Some(channels) = channels.filter(|c| *c > 0) {
        s.set("Channel(s)", channels);
    }

    let mut parts = boxes(entry.get(start..).unwrap_or_default());
    // QuickTime packs them once more.
    if let Some((_, inner)) = parts.iter().find(|b| b.0 == b"wave") {
        let inner = boxes(inner);
        parts.extend(inner);
    }
    for (name, body) in parts {
        match name {
            b"esds" => {
                let Some(setup) = es_descriptor(body) else {
                    continue;
                };
                let object = Bits::new(setup.config).u(5).unwrap_or(0);
                let id = match setup.object {
                    0x40 if object > 0 => format!("mp4a-40-{object}"),
                    other => format!("mp4a-{other:02X}"),
                };
                s.set("CodecID", id);
                match setup.object {
                    0x69 | 0x6B => s.set("Format", "MPEG Audio"),
                    0xA5 => s.set("Format", "AC-3"),
                    0xA6 => s.set("Format", "E-AC-3"),
                    0xA9 => s.set("Format", "DTS"),
                    0xAD => s.set("Format", "Opus"),
                    _ => s.set("Format", "AAC"),
                }
                let uneven = t.sizes.windows(2).any(|pair| pair[0] != pair[1]);
                s.set("BitRate_Mode", if uneven { "VBR" } else { "CBR" });
                if setup.maximum > 0 && setup.maximum >= setup.average {
                    s.set("BitRate_Maximum", setup.maximum);
                }
                data.config = setup.config.to_vec();
            }
            b"dOps" => data.config = [b"OpusHead", body].concat(),
            b"dfLa" => data.config = body.get(4..).unwrap_or_default().to_vec(),
            b"alac" => data.config = body.get(4..).unwrap_or_default().to_vec(),
            b"enda" => little = Some(body.last() == Some(&1)),
            b"pcmC" => {
                little = body.get(4).map(|flags| flags & 1 == 1);
                depth = body.get(5).map(|d| u16::from(*d));
            }
            b"dec3" => {
                // Object audio is announced after the list of substreams.
                if let Some([1, objects]) = body.last_chunk::<2>() {
                    s.set("Format_AdditionalFeatures", "JOC");
                    let name = "Dolby Digital Plus with Dolby Atmos";
                    s.set("Format_Commercial_IfAny", name);
                    let shown = ("Complexity index".to_owned(), objects.to_string());
                    s.extra_as("ComplexityIndex", &objects.to_string(), Some(shown));
                }
            }
            _ => {}
        }
    }
    let format = s.get("Format").unwrap_or_default().to_owned();
    data.frames = frames(source, t, &format);
    codec::probe(s, &data);
    if format == "PCM" {
        pcm(s, depth, little);
        return;
    }
    if format == "Opus" {
        s.set("BitRate_Mode", "VBR");
    }

    // Frames that the edit cuts off count only for the source.
    let count = t.sizes.len();
    let total = t.total();
    let ms = s.number("Duration").unwrap_or(0.0);
    let per_frame =
        t.times.first().map_or(0.0, |x| f64::from(x.1)) * 1000.0 / f64::from(t.timescale.max(1));
    let played = (ms / per_frame).round() as usize;
    if s.has("Source_Duration") && played > 0 && played < count {
        let sizes = t.sizes[..played].iter().map(|&x| u64::from(x));
        s.set("FrameCount", played);
        s.set("StreamSize", sizes.sum::<u64>());
        s.set("Source_FrameCount", count);
        s.set("Source_StreamSize", total);
    } else if count > 0 {
        s.set("FrameCount", count);
        s.set("StreamSize", total);
    }
    let whole = s.number("Source_Duration").or(s.number("Duration"));
    if let Some(whole) = whole.filter(|ms| *ms > 0.0)
        && !s.is("BitRate_Mode", "CBR")
    {
        let rate = total as f64 * 8000.0 / whole;
        s.set("BitRate", format!("{:.0}", rate.floor()));
    }
    if let Some((_, start)) = t.edit.filter(|(_, start)| *start > 0) {
        let delay = start as f64 * 1000.0 / f64::from(t.timescale.max(1));
        s.extra_as("Source_Delay", &format!("-{delay:.0}"), None);
        s.extra_as("Source_Delay_Source", "Container", None);
    }
}

fn pcm(s: &mut Stream, depth: Option<u16>, little: Option<bool>) {
    let id = s.get("CodecID").unwrap_or_default().to_owned();
    let (depth, little, sign) = match id.as_str() {
        "sowt" => (depth, true, "Signed"),
        "twos" => (depth, false, "Signed"),
        "raw" => (Some(8), false, "Unsigned"),
        "in24" => (Some(24), little.unwrap_or(false), "Signed"),
        "in32" => (Some(32), little.unwrap_or(false), "Signed"),
        "fl32" => (Some(32), little.unwrap_or(false), "Float"),
        "fl64" => (Some(64), little.unwrap_or(false), "Float"),
        "fpcm" => (depth, little.unwrap_or(false), "Float"),
        _ => (depth, little.unwrap_or(false), "Signed"),
    };
    s.set(
        "Format_Settings_Endianness",
        if little { "Little" } else { "Big" },
    );
    s.set("Format_Settings_Sign", sign);
    s.set("BitRate_Mode", "CBR");
    let channels = s.number("Channel(s)").unwrap_or(0.0);
    codec::default_layout(s, channels as u32);
    if let Some(depth) = depth.filter(|d| *d > 0) {
        s.set("BitDepth", depth);
        let rate = s.number("SamplingRate").unwrap_or(0.0);
        s.set("BitRate", rate * channels * f64::from(depth));
    }
}

fn user_data(report: &mut Report, body: &[u8]) {
    for (name, body) in boxes(body) {
        match name {
            b"meta" => metadata(report, body),
            b"chpl" => {
                let _ = chapter_list(report, body);
            }
            // Text with its length and language in front.
            [0xA9, ..] => {
                let len = be16(body, 0).unwrap_or(0).into();
                let value = body.get(4..).unwrap_or_default();
                let value = text(&value[..value.len().min(len)]);
                let name = crate::bits::latin1(name);
                tags::set(report.general_mut(), &name, &value);
            }
            _ => {}
        }
    }
}

fn chapter_list(report: &mut Report, body: &[u8]) -> Option<()> {
    let mut at = if *body.first()? == 1 { 8 } else { 4 };
    let count = *body.get(at)?;
    at += 1;
    let mut menu = Stream::new(Kind::Menu);
    for _ in 0..count {
        let start = be(body, at, 8)?;
        let len = usize::from(*body.get(at + 8)?);
        let name = text(body.get(at + 9..at + 9 + len)?);
        menu.extra(&format::clock(start as f64 / 10_000.0), name);
        at += 9 + len;
    }
    report.push(menu);
    Some(())
}

fn metadata(report: &mut Report, body: &[u8]) {
    // QuickTime has no version in front.
    let body = match body.get(4..8) {
        Some(b"hdlr" | b"keys" | b"ilst") => body,
        _ => body.get(4..).unwrap_or_default(),
    };
    let keys: Vec<String> = child(body, &[b"keys"])
        .and_then(|keys| keys.get(8..))
        .map(|keys| boxes(keys).iter().map(|key| text(key.1)).collect())
        .unwrap_or_default();
    let Some(list) = child(body, &[b"ilst"]) else {
        return;
    };
    for (name, item) in boxes(list) {
        let parts = boxes(item);
        let part = |name: &[u8; 4]| parts.iter().find(|p| p.0 == name).map(|p| p.1);
        let Some(data) = part(b"data") else { continue };
        let (kind, value) = (
            be32(data, 0).unwrap_or(0),
            data.get(8..).unwrap_or_default(),
        );
        let index = be32(name, 0).unwrap_or(0) as usize;
        let name = match name {
            b"----" => part(b"name").and_then(|n| n.get(4..)).map(text),
            _ => match keys.get(index.wrapping_sub(1)) {
                Some(key) => Some(key.clone()),
                None => Some(crate::bits::latin1(name)),
            },
        };
        let Some(name) = name else { continue };
        let value = match name.as_str() {
            "covr" => {
                for (_, data) in parts.iter().filter(|p| p.0 == b"data") {
                    let picture = data.get(8..).unwrap_or_default();
                    tags::cover(report, picture, "Cover", "", "moov-meta-covr");
                }
                continue;
            }
            "trkn" | "disk" => {
                let (Some(number), Some(all)) = (be16(value, 2), be16(value, 4)) else {
                    continue;
                };
                match all {
                    0 => number.to_string(),
                    all => format!("{number}/{all}"),
                }
            }
            "gnre" => {
                let number = be16(value, 0).unwrap_or(0).saturating_sub(1);
                tags::genre(&number.to_string())
            }
            // Playback data of iTunes.
            "iTunSMPB" | "iTunNORM" => continue,
            _ if kind == 1 => String::from_utf8_lossy(value).into_owned(),
            _ if (1..=8).contains(&value.len()) => {
                be(value, 0, value.len()).unwrap_or(0).to_string()
            }
            _ => continue,
        };
        tags::set(report.general_mut(), &name, &value);
    }
}
