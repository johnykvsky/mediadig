//! Windows Media: .wmv, .wma and .asf.

use super::riff;
use super::ts::set_measured_rate;
use crate::bits::{be, le, le16, le32, text};
use crate::codec::{self, Data};
use crate::format;
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use crate::tags;

/// The first eight bytes of each identifier are enough to tell them apart.
mod id {
    pub const HEADER: u64 = 0x3026_B275_8E66_CF11;
    pub const FILE: u64 = 0xA1DC_AB8C_47A9_CF11;
    pub const STREAM: u64 = 0x9107_DCB7_B7A9_CF11;
    pub const AUDIO: u64 = 0x409E_69F8_4D5B_CF11;
    pub const VIDEO: u64 = 0xC0EF_19BC_4D5B_CF11;
    pub const DESCRIPTION: u64 = 0x3326_B275_8E66_CF11;
    pub const MORE_DESCRIPTION: u64 = 0x40A4_D0D2_07E3_D211;
    pub const EXTENSION: u64 = 0xB503_BF5F_2EA9_CF11;
    pub const MORE_STREAM: u64 = 0xCBA5_E614_72C6_3243;
    pub const METADATA: u64 = 0xEACB_F8C5_AF5B_7748;
    pub const LIBRARY: u64 = 0x941C_2344_9894_D149;
    pub const LANGUAGES: u64 = 0xA946_437C_E0EF_FC4B;
    pub const DATA: u64 = 0x3626_B275_8E66_CF11;
}

/// Data packets are read up to here, to measure the frame rate.
const MAX_SCAN: u64 = 16 * 1024 * 1024;

pub fn recognise(head: &[u8]) -> bool {
    be(head, 0, 8) == Some(id::HEADER)
}

/// The objects in `bytes`: identifier and content.
fn objects(bytes: &[u8]) -> Vec<(u64, &[u8])> {
    let mut found = Vec::new();
    let mut at = 0;
    while let (Some(id), Some(size)) = (be(bytes, at, 8), le(bytes, at + 16, 8)) {
        let end = usize::try_from(size).ok().and_then(|s| at.checked_add(s));
        let Some(body) = end.and_then(|end| bytes.get(at + 24..end)) else {
            break;
        };
        found.push((id, body));
        at += 24 + body.len();
    }
    found
}

fn utf16(bytes: &[u8]) -> String {
    let units = bytes.as_chunks::<2>().0.iter();
    let units: Vec<u16> = units.map(|&unit| u16::from_le_bytes(unit)).collect();
    let text = String::from_utf16_lossy(&units);
    text.trim_matches(|c: char| c == '\0' || c.is_whitespace())
        .to_owned()
}

/// A value of a tag as text. Type 1 is binary.
fn value(kind: u16, bytes: &[u8]) -> String {
    match kind {
        0 => utf16(bytes),
        2 => match le(bytes, 0, bytes.len().min(4)) {
            Some(0) => "No".to_owned(),
            _ => "Yes".to_owned(),
        },
        3..=5 => le(bytes, 0, bytes.len().min(8)).map_or(String::new(), |n| n.to_string()),
        _ => String::new(),
    }
}

struct Track {
    number: u8,
    stream: Stream,
    data: Data,
    /// Time stamps of its frames in milliseconds.
    times: Vec<u32>,
}

#[derive(Default)]
struct Header {
    tracks: Vec<Track>,
    /// Stream, length of a frame in 100 ns, and number of the language.
    more: Vec<(u8, u64, u16)>,
    languages: Vec<String>,
    /// Stream, name and value.
    metadata: Vec<(u8, String, u64)>,
    packet: u32,
    broadcast: bool,
}

pub fn parse(source: &Source, report: &mut Report) -> Option<()> {
    report.general_mut().set("Format", "Windows Media");
    let size = le(&source.exact(16, 8)?, 0, 8)?;
    let bytes = source.read(30, size.saturating_sub(30));
    let mut header = Header::default();
    for (id, body) in objects(&bytes) {
        let _ = object(report, &mut header, id, body);
    }
    let general = report.general_mut();
    general.set("HeaderSize", size);
    let data = source
        .exact(size, 24)
        .filter(|d| be(d, 0, 8) == Some(id::DATA));
    if let Some(data) = data {
        general.set("DataSize", le(&data, 16, 8)?.min(source.len() - size));
        frames(source, size + 50, &mut header);
    }

    let whole = report.general().number("Duration");
    let mode = report.general().get("OverallBitRate_Mode");
    let mode = mode.filter(|_| header.tracks.len() == 1).map(str::to_owned);
    for (order, mut track) in header.tracks.into_iter().enumerate() {
        let s = &mut track.stream;
        s.set("StreamOrder", order);
        s.set("ID", track.number);
        if let Some((_, length, language)) = header.more.iter().find(|m| m.0 == track.number) {
            if s.kind == Kind::Video && *length > 0 {
                let rate = 10_000_000.0 / *length as f64;
                set_measured_rate(s, rate);
            }
            if let Some(code) = header.languages.get(usize::from(*language)) {
                s.set("Language", code.to_lowercase());
            }
        }
        let shape = |name: &str| {
            let own = |m: &&(u8, String, u64)| [0, track.number].contains(&m.0) && m.1 == name;
            header.metadata.iter().find(own).map(|m| m.2 as f64)
        };
        if let (Kind::Video, Some(x), Some(y)) =
            (s.kind, shape("AspectRatioX"), shape("AspectRatioY"))
            && x > 0.0
            && y > 0.0
        {
            s.set("PixelAspectRatio", format!("{:.3}", x / y));
        }
        if let Some(mode) = &mode {
            s.set("BitRate_Mode", mode);
        }
        codec::probe(s, &track.data);
        if s.kind == Kind::Video && !s.has("FrameRate_Num") && !s.has("FrameRate") {
            measure(s, &mut track.times);
        }
        if let Some(whole) = whole {
            s.set_new("Duration", format!("{whole:.0}"));
        }
        report.push(track.stream);
    }
    let title = report.general().get("Title").map(str::to_owned);
    if report.count(Kind::Video) == 0 {
        tags::title_is_track(report.general_mut());
    } else if let Some(title) = title {
        report.general_mut().set("Movie", title);
    }
    Some(())
}

fn object(report: &mut Report, header: &mut Header, id: u64, body: &[u8]) -> Option<()> {
    let general = report.general_mut();
    match id {
        id::FILE => {
            // Counted in 100 ns since 1601.
            let created = le(body, 24, 8)? / 10_000_000;
            if created > 11_644_473_600 {
                let date = format::date(created as i64 - 11_644_473_600);
                general.set("Encoded_Date", date);
            }
            header.broadcast = le32(body, 64)? & 1 != 0;
            let (length, before) = (le(body, 40, 8)? / 10_000, le(body, 56, 8)?);
            if !header.broadcast && length > before {
                general.set("Duration", length - before);
            }
            header.packet = le32(body, 68)?;
            general.set("OverallBitRate_Maximum", le32(body, 76)?);
        }
        id::STREAM => header.tracks.extend(track(body)),
        id::EXTENSION => {
            for (id, body) in objects(body.get(22..)?) {
                let _ = object(report, header, id, body);
            }
        }
        id::MORE_STREAM => {
            let number = le16(body, 48)? as u8 & 0x7F;
            header
                .more
                .push((number, le(body, 52, 8)?, le16(body, 50)?));
            // The description of the stream can be inside, after its names.
            let (names, extensions) = (le16(body, 60)?, le16(body, 62)?);
            let mut at = 64;
            for _ in 0..names {
                at += 4 + usize::from(le16(body, at + 2)?);
            }
            for _ in 0..extensions {
                at += 22 + le32(body, at + 18)? as usize;
            }
            for (_, body) in objects(body.get(at..)?)
                .iter()
                .filter(|o| o.0 == id::STREAM)
            {
                header.tracks.extend(track(body));
            }
        }
        id::LANGUAGES => {
            let mut at = 2;
            for _ in 0..le16(body, 0)? {
                let len = usize::from(*body.get(at)?);
                header
                    .languages
                    .push(utf16(body.get(at + 1..at + 1 + len)?));
                at += 1 + len;
            }
        }
        id::DESCRIPTION => {
            let mut at = 10;
            let names = ["TITLE", "ARTIST", "COPYRIGHT", "COMMENT", "Rating"];
            for (index, name) in names.into_iter().enumerate() {
                let len = usize::from(le16(body, index * 2)?);
                let value = utf16(body.get(at..at + len)?);
                at += len;
                match name {
                    "Rating" => general.set("Rating", value),
                    name => tags::set(general, name, &value),
                }
            }
        }
        id::MORE_DESCRIPTION => {
            let mut at = 2;
            for _ in 0..le16(body, 0)? {
                let len = usize::from(le16(body, at)?);
                let name = utf16(body.get(at + 2..at + 2 + len)?);
                at += 2 + len;
                let (kind, len) = (le16(body, at)?, usize::from(le16(body, at + 2)?));
                let content = body.get(at + 4..at + 4 + len)?;
                at += 4 + len;
                tag(report, &name, kind, content);
            }
        }
        id::METADATA | id::LIBRARY => {
            let mut at = 2;
            for _ in 0..le16(body, 0)? {
                let (stream, kind) = (le16(body, at + 2)?, le16(body, at + 6)?);
                let name_len = usize::from(le16(body, at + 4)?);
                let len = le32(body, at + 8)? as usize;
                at += 12;
                let name = utf16(body.get(at..at + name_len)?);
                at += name_len;
                let content = body.get(at..at.checked_add(len)?)?;
                at += len;
                if name.starts_with("AspectRatio") {
                    let number = le(content, 0, len.min(8))?;
                    header.metadata.push((stream as u8, name, number));
                } else if stream == 0 {
                    tag(report, &name, kind, content);
                }
            }
        }
        _ => {}
    }
    Some(())
}

/// Tags of Windows Media have names such as "WM/AlbumTitle".
fn tag(report: &mut Report, name: &str, kind: u16, content: &[u8]) {
    if name == "WM/Picture" {
        let _ = picture(report, content);
        return;
    }
    let general = report.general_mut();
    let value = value(kind, content);
    let name = match name {
        "Title" => "TITLE",
        "Author" | "WM/Author" => "ARTIST",
        "Description" => "COMMENT",
        "WM/AlbumTitle" => "ALBUM",
        "WM/AlbumArtist" => "ALBUMARTIST",
        "WM/Genre" => "GENRE",
        "WM/Year" => "DATE",
        "WM/TrackNumber" => "TRACK",
        "WM/PartOfSet" => "DISC",
        "WM/Composer" => "COMPOSER",
        "WM/Conductor" => "CONDUCTOR",
        "WM/Writer" => "LYRICIST",
        "WM/Director" => "DIRECTOR",
        "WM/Publisher" => "PUBLISHER",
        "WM/BeatsPerMinute" => "BPM",
        "WM/ISRC" => "ISRC",
        "WM/Lyrics" => "LYRICS",
        "WM/EncodedBy" => "ENCODED_BY",
        "WM/ToolName" | "WM/EncodingSettings" => "ENCODER",
        "IsVBR" => {
            let mode = if value == "Yes" { "VBR" } else { "CBR" };
            general.set("OverallBitRate_Mode", mode);
            return;
        }
        // Data for players, not for people.
        "WMFSDKVersion"
        | "WMFSDKNeeded"
        | "WM/WMADRCPeakReference"
        | "WM/WMADRCAverageReference"
        | "DeviceConformanceTemplate"
        | "WM/Track"
        | "ASFLeakyBucketPairs"
        | "VBR Peak"
        | "Buffer Average"
        | "WM/MediaPrimaryClassID"
        | "WM/MediaClassPrimaryID"
        | "WM/MediaClassSecondaryID"
        | "WM/UniqueFileIdentifier" => return,
        name => name.strip_prefix("WM/").unwrap_or(name),
    };
    tags::set(general, name, &value);
}

fn picture(report: &mut Report, content: &[u8]) -> Option<()> {
    let kind = (*content.first()?).into();
    let len = le32(content, 1)? as usize;
    // Two names, each with an empty character at its end.
    let mut at = 5;
    let mut name = || {
        let start = at;
        while content.get(at..at + 2)? != [0, 0] {
            at += 2;
        }
        at += 2;
        Some(utf16(&content[start..at]))
    };
    let mime = name()?;
    name()?;
    let picture = content.get(at..at.checked_add(len)?)?;
    tags::cover(
        report,
        picture,
        tags::picture_kind(kind),
        &mime,
        "WM/Picture",
    );
    Some(())
}

fn track(body: &[u8]) -> Option<Track> {
    let kind = match be(body, 0, 8)? {
        id::AUDIO => Kind::Audio,
        id::VIDEO => Kind::Video,
        _ => return None,
    };
    let len = le32(body, 40)? as usize;
    let number = le16(body, 48)? as u8 & 0x7F;
    let setup = body.get(54..54usize.checked_add(len)?)?;
    let mut s = Stream::new(kind);
    let mut data = Data::default();
    if kind == Kind::Audio {
        riff::wave_format(&mut s, setup)?;
        let bytes = le32(setup, 8)?;
        s.set("BitRate", u64::from(bytes) * 8);
        match le16(setup, 0)? {
            0x160 => s.set("Format_Version", 1),
            0x161 => s.set("Format_Version", 2),
            0x162 => s.set("Format_Profile", "Pro"),
            0x163 => {
                s.set("Format_Profile", "Lossless");
                s.set("Compression_Mode", "Lossless");
            }
            0x0A => s.set("Format_Profile", "Voice"),
            _ => {}
        }
        data.config = setup.get(18..).unwrap_or_default().to_vec();
    } else {
        let bitmap = setup.get(11..)?;
        riff::video_codec(&mut s, &text(bitmap.get(16..20)?));
        s.set("Width", le32(bitmap, 4)?);
        s.set("Height", (le32(bitmap, 8)? as i32).unsigned_abs());
        data.config = bitmap.get(40..).unwrap_or_default().to_vec();
    }
    Some(Track {
        number,
        stream: s,
        data,
        times: Vec::new(),
    })
}

/// Collects the time stamps and the first frames from the data packets.
fn frames(source: &Source, start: u64, header: &mut Header) {
    let size = u64::from(header.packet);
    if size < 16 || header.tracks.iter().all(|t| t.stream.kind != Kind::Video) {
        return;
    }
    let end = source.len().min(start + MAX_SCAN);
    let mut at = start;
    while at + size <= end {
        let packet = source.read(at, size);
        // Broken packets are skipped: all have the same size.
        let _ = payloads(&packet, &mut header.tracks);
        at += size;
    }
}

fn payloads(packet: &[u8], tracks: &mut [Track]) -> Option<()> {
    let mut at = 0;
    if packet.first()? & 0x80 != 0 {
        at = 1 + usize::from(packet[0] & 15);
    }
    let (lengths, kinds) = (*packet.get(at)?, *packet.get(at + 1)?);
    at += 2;
    // Sizes of 0, 1, 2 or 4 bytes, as said by two bits.
    let number = |at: &mut usize, code: u8| {
        let len = [0, 1, 2, 4][usize::from(code & 3)];
        *at += len;
        le(packet, *at - len, len)
    };
    number(&mut at, lengths >> 5)?;
    number(&mut at, lengths >> 1)?;
    let padding = number(&mut at, lengths >> 3)? as usize;
    at += 6;
    let end = packet.len().checked_sub(padding)?;
    let several = lengths & 1 != 0;
    let mut left = 1;
    let mut size_code = 0;
    if several {
        let flags = *packet.get(at)?;
        at += 1;
        left = flags & 63;
        size_code = flags >> 6;
    }
    for _ in 0..left {
        let stream = *packet.get(at)? & 0x7F;
        at += 1;
        number(&mut at, kinds >> 4)?;
        let offset = number(&mut at, kinds >> 2)?;
        let extra = number(&mut at, kinds)? as usize;
        let time = le32(packet, at + 4);
        at += extra;
        let len = match several {
            true => number(&mut at, size_code)? as usize,
            false => end.checked_sub(at)?,
        };
        let body = packet.get(at..at + len)?;
        at += len;
        // One byte stands for a group of small frames, which only audio has.
        let Some(track) = tracks.iter_mut().find(|t| t.number == stream) else {
            continue;
        };
        if track.stream.kind != Kind::Video || extra < 8 {
            continue;
        }
        if offset == 0 {
            track.times.push(time?);
            if track.data.frames.len() < 8 {
                track.data.frames.push(body.to_vec());
            }
        } else if track.times.len() == track.data.frames.len()
            && let Some(frame) = track.data.frames.last_mut()
        {
            frame.extend(body);
        }
    }
    Some(())
}

/// Frame rate from the time stamps, which are whole milliseconds.
fn measure(s: &mut Stream, times: &mut [u32]) {
    times.sort_unstable();
    if let [first, .., last] = times[..]
        && last > first
        && times.len() > 10
    {
        let rate = (times.len() - 1) as f64 * 1000.0 / f64::from(last - first);
        set_measured_rate(s, rate);
    }
}
