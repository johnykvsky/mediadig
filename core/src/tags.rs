//! Tags: ID3, Vorbis comments, and names that all formats share.

use crate::bits::{be, le32, text};
use crate::image;
use crate::model::{Cover, Kind, Report, Stream};
use crate::source::Source;
use crate::tables;

/// Fills a general field by a tag name of any format, or keeps it as an extra value.
pub fn set(general: &mut Stream, name: &str, value: &str) {
    let value = value.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if value.is_empty() {
        return;
    }
    let lines: Vec<&str> = value.lines().filter(|l| !l.trim().is_empty()).collect();
    let value = &lines.join(" / ");
    let upper = name.to_uppercase();
    let field = match upper.as_str() {
        "TITLE" | "TIT2" | "TT2" | "©NAM" | "INAM" => "Title",
        "ARTIST" | "TPE1" | "TP1" | "©ART" | "PERFORMER" => "Performer",
        "ALBUM" | "TALB" | "TAL" | "©ALB" => "Album",
        "ALBUMARTIST" | "ALBUM_ARTIST" | "ALBUM ARTIST" | "TPE2" | "TP2" | "AART" => {
            "Album/Performer"
        }
        "GENRE" | "TCON" | "TCO" | "©GEN" | "GNRE" | "IGNR" => "Genre",
        "DATE"
        | "DATE_RELEASED"
        | "DATE_RECORDED"
        | "YEAR"
        | "TYER"
        | "TYE"
        | "TDRC"
        | "©DAY"
        | "ICRD"
        | "COM.APPLE.QUICKTIME.CREATIONDATE" => "Recorded_Date",
        "TDRL" => "Released_Date",
        "TDOR" | "TORY" | "ORIGINALDATE" => "Original/Released_Date",
        "COMMENT" | "COMM" | "COM" | "©CMT" | "ICMT" => "Comment",
        "DESCRIPTION" | "DESC" | "©DES" => "Description",
        "SYNOPSIS" | "LDES" => "Synopsis",
        "COMPOSER" | "TCOM" | "TCM" | "©WRT" => "Composer",
        "CONDUCTOR" | "TPE3" => "Conductor",
        "LYRICIST" | "TEXT" => "Lyricist",
        "DIRECTOR" | "©DIR" | "IART" => "Director",
        "ACTOR" => "Actor",
        "PUBLISHER" | "TPUB" | "TPB" | "ORGANIZATION" => "Publisher",
        "LABEL" => "Label",
        "COPYRIGHT" | "TCOP" | "TCR" | "CPRT" | "©CPY" | "ICOP" => "Copyright",
        "ISRC" | "TSRC" => "ISRC",
        "BPM" | "TBPM" | "TMPO" => "BPM",
        "LYRICS" | "USLT" | "ULT" | "©LYR" | "UNSYNCEDLYRICS" => "Lyrics",
        "GROUPING" | "TIT1" | "©GRP" => "Grouping",
        "ENCODER" | "ENCODING_TOOL" | "TSSE" | "TSS" | "©TOO" | "©SWR" | "ISFT" | "WRITING_APP" => {
            "Encoded_Application"
        }
        "ENCODED_BY" | "TENC" | "TEN" | "©ENC" => "EncodedBy",
        "IPRD" => "OriginalSourceForm/Name",
        "TRACK" | "TRACKNUMBER" | "TRCK" | "TRK" | "TRKN" | "IPRT" | "ITRK" => {
            return position(general, "Track/Position", "Track/Position_Total", value);
        }
        "DISC" | "DISCNUMBER" | "TPOS" | "TPA" | "DISK" => {
            return position(general, "Part/Position", "Part/Position_Total", value);
        }
        "TRACKTOTAL" | "TOTALTRACKS" => "Track/Position_Total",
        "DISCTOTAL" | "TOTALDISCS" => "Part/Position_Total",
        _ => "",
    };
    match tables::field(Kind::General, field) {
        // A second artist, genre and so on.
        Some(field) => match general.get(field.name).map(str::to_owned) {
            Some(old) if old.split(" / ").any(|part| part == value) => {}
            Some(old) if ["Performer", "Genre", "Composer", "Actor"].contains(&field.name) => {
                general.set(field.name, format!("{old} / {value}"));
            }
            Some(_) => {}
            None => general.set(field.name, value),
        },
        None => general.extra(name, value),
    }
}

fn position(general: &mut Stream, field: &'static str, total: &'static str, value: &str) {
    let (number, all) = value.split_once('/').unwrap_or((value, ""));
    general.set_new(field, number.trim());
    general.set_new(total, all.trim());
}

/// In audio files the title is that of a track.
pub fn title_is_track(general: &mut Stream) {
    if let Some(title) = general.get("Title").map(str::to_owned) {
        general.set_new("Track", title);
    }
}

pub fn cover(report: &mut Report, bytes: &[u8], kind: &str, mime: &str, muxing: &'static str) {
    let mut stream = Stream::new(Kind::Image);
    if image::probe(&mut stream, bytes).is_none() {
        return;
    }
    stream.set("Type", kind);
    stream.set("MuxingMode", muxing);
    stream.set("StreamSize", bytes.len());
    report.push(stream);
    report.covers.push(Cover {
        bytes: bytes.to_vec(),
    });
    let general = report.general_mut();
    general.set("Cover", "Yes");
    general.set_new("Cover_Type", kind);
    general.set_new("Cover_Mime", mime);
}

/// Meaning of the picture type in ID3 and FLAC.
pub fn picture_kind(code: u32) -> &'static str {
    match code {
        1 => "File icon",
        2 => "File icon (other)",
        3 => "Cover",
        4 => "Cover (back)",
        5 => "Leaflet page",
        6 => "Cover (media)",
        7 => "Lead artist",
        8 => "Artist",
        9 => "Conductor",
        10 => "Band",
        11 => "Composer",
        12 => "Lyricist",
        13 => "Recording location",
        14 => "During recording",
        15 => "During performance",
        16 => "Screen capture",
        18 => "Illustration",
        19 => "Logo (band)",
        20 => "Logo (publisher)",
        _ => "Picture",
    }
}

/// `KEY=value` pairs. `body` starts with the length of the vendor name.
pub fn vorbis_comments(report: &mut Report, body: &[u8]) -> Option<()> {
    let mut at = 4 + le32(body, 0)? as usize;
    let count = le32(body, at)?;
    at += 4;
    let mut chapters = Vec::new();
    for _ in 0..count {
        let len = le32(body, at)? as usize;
        let pair = String::from_utf8_lossy(body.get(at + 4..at + 4 + len)?);
        at += 4 + len;
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        let upper = name.to_uppercase();
        if upper == "METADATA_BLOCK_PICTURE" {
            if let Some(picture) = base64(value) {
                let _ = flac_picture(report, &picture, "Vorbis comment");
            }
        } else if let Some(rest) = upper.strip_prefix("CHAPTER") {
            chapters.push((rest.to_owned(), value.to_owned()));
        } else if upper != "WAVEFORMATEXTENSIBLE_CHANNEL_MASK" {
            set(report.general_mut(), name, value);
        }
    }
    // CHAPTER001=00:00:00.000 and CHAPTER001NAME=Opening
    let mut menu = Stream::new(Kind::Menu);
    for (number, time) in &chapters {
        if number.bytes().all(|b| b.is_ascii_digit()) {
            let wanted = format!("{number}NAME");
            let name = chapters.iter().find(|(n, _)| *n == wanted);
            menu.extra(time, name.map_or(number, |(_, name)| name));
        }
    }
    if !menu.extras.is_empty() {
        report.push(menu);
    }
    Some(())
}

pub fn flac_picture(report: &mut Report, body: &[u8], muxing: &'static str) -> Option<()> {
    let number = |at| be(body, at, 4).map(|v| v as usize);
    let kind = number(0)? as u32;
    let mime_len = number(4)?;
    let mime = text(body.get(8..8 + mime_len)?);
    let at = 8 + mime_len;
    let at = at + 4 + number(at)? + 16;
    let len = number(at)?;
    let picture = body.get(at + 4..at + 4 + len)?;
    cover(report, picture, picture_kind(kind), &mime, muxing);
    Some(())
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut buffer, mut bits) = (0u32, 0);
    for byte in text.bytes().filter(|b| !b.is_ascii_whitespace()) {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        buffer = buffer << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

fn synchsafe(bytes: &[u8]) -> Option<usize> {
    let bytes = bytes.get(..4)?;
    let sum = |sum, &b: &u8| sum << 7 | usize::from(b & 0x7F);
    Some(bytes.iter().fold(0, sum))
}

/// Size of the ID3v2 tag at the start, 0 if there is none.
pub fn id3v2_size(head: &[u8]) -> u64 {
    if !head.starts_with(b"ID3") || head.len() < 10 {
        return 0;
    }
    let footer = if head[5] & 0x10 != 0 { 10 } else { 0 };
    synchsafe(&head[6..]).map_or(0, |size| size as u64 + 10 + footer)
}

pub fn id3v2(report: &mut Report, tag: &[u8]) -> Option<()> {
    let (version, flags) = (*tag.get(3)?, *tag.get(5)?);
    let mut body = tag.get(10..)?.to_vec();
    // Up to version 2.3 the whole tag is protected against looking like audio.
    if flags & 0x80 != 0 && version < 4 {
        body = resynchronise(&body);
    }
    let mut at = 0;
    if flags & 0x40 != 0 && version >= 3 {
        at = match version {
            3 => be(&body, 0, 4)? as usize + 4,
            _ => synchsafe(&body)?,
        };
    }
    let head = if version == 2 { 6 } else { 10 };
    while let Some(header) = body.get(at..at + head) {
        if header[0] == 0 {
            break;
        }
        let (id, size, frame_flags) = match version {
            2 => (&header[..3], be(header, 3, 3)? as usize, 0),
            3 => (&header[..4], be(header, 4, 4)? as usize, 0),
            _ => (&header[..4], synchsafe(&header[4..])?, header[9]),
        };
        let id = text(id);
        let mut content = body.get(at + head..at + head + size)?.to_vec();
        at += head + size;
        // Compressed and encrypted frames are rare.
        if frame_flags & 0x0C != 0 {
            continue;
        }
        if frame_flags & 1 != 0 {
            content.drain(..4.min(content.len()));
        }
        if frame_flags & 2 != 0 {
            content = resynchronise(&content);
        }
        let _ = id3_frame(report, &id, &content);
    }
    Some(())
}

fn resynchronise(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut last = 0;
    for &byte in bytes {
        if !(last == 0xFF && byte == 0) {
            out.push(byte);
        }
        last = byte;
    }
    out
}

/// Splits after the first terminator of the given encoding.
fn split_text(encoding: u8, bytes: &[u8]) -> (&[u8], &[u8]) {
    if encoding == 1 || encoding == 2 {
        let end = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .position(|pair| *pair == [0, 0]);
        return end.map_or((bytes, &[]), |e| (&bytes[..e * 2], &bytes[e * 2 + 2..]));
    }
    let end = bytes.iter().position(|&b| b == 0);
    end.map_or((bytes, &[]), |e| (&bytes[..e], &bytes[e + 1..]))
}

fn decode(encoding: u8, bytes: &[u8]) -> String {
    match encoding {
        1 | 2 => {
            let (little, bytes) = match bytes {
                [0xFF, 0xFE, rest @ ..] => (true, rest),
                [0xFE, 0xFF, rest @ ..] => (false, rest),
                _ => (false, bytes),
            };
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&pair| match little {
                    true => u16::from_le_bytes(pair),
                    false => u16::from_be_bytes(pair),
                })
                .collect();
            String::from_utf16_lossy(&units)
        }
        3 => String::from_utf8_lossy(bytes).into_owned(),
        _ => crate::bits::latin1(bytes),
    }
}

fn id3_frame(report: &mut Report, id: &str, content: &[u8]) -> Option<()> {
    let (&encoding, rest) = content.split_first()?;
    match id {
        "APIC" | "PIC" => {
            let (mime, rest) = match id {
                "PIC" => (String::new(), rest.get(3..)?),
                _ => {
                    let (mime, rest) = split_text(0, rest);
                    (text(mime), rest)
                }
            };
            let (&kind, rest) = rest.split_first()?;
            let (_, picture) = split_text(encoding, rest);
            let kind = picture_kind(kind.into());
            cover(report, picture, kind, &mime, "ID3v2 APIC");
        }
        "TXXX" | "TXX" => {
            let (name, value) = split_text(encoding, rest);
            let (name, value) = (decode(encoding, name), decode(encoding, value));
            set(report.general_mut(), &name, &value);
        }
        "COMM" | "COM" | "USLT" | "ULT" => {
            let (name, value) = split_text(encoding, rest.get(3..)?);
            let name = decode(encoding, name);
            // Programs store technical data as comments with a name.
            if !name.starts_with("iTun") {
                set(report.general_mut(), id, &decode(encoding, value));
            }
        }
        "TCON" | "TCO" => {
            let value = decode(encoding, rest);
            set(report.general_mut(), id, &genre(value.trim_matches('\0')));
        }
        _ if id.starts_with('T') => {
            let value = decode(encoding, rest);
            let value = value.trim_end_matches('\0').replace('\0', " / ");
            let known = ["TLEN", "TFLT", "TSOP", "TSOA", "TSOT", "TSO2", "TSOC"];
            if !known.contains(&id) {
                set(report.general_mut(), id, &value);
            }
        }
        _ => {}
    }
    Some(())
}

const GENRES: &str = "Blues;Classic Rock;Country;Dance;Disco;Funk;Grunge;Hip-Hop;Jazz;Metal;\
New Age;Oldies;Other;Pop;R&B;Rap;Reggae;Rock;Techno;Industrial;Alternative;Ska;Death Metal;\
Pranks;Soundtrack;Euro-Techno;Ambient;Trip-Hop;Vocal;Jazz+Funk;Fusion;Trance;Classical;\
Instrumental;Acid;House;Game;Sound Clip;Gospel;Noise;Alternative Rock;Bass;Soul;Punk;Space;\
Meditative;Instrumental Pop;Instrumental Rock;Ethnic;Gothic;Darkwave;Techno-Industrial;\
Electronic;Pop-Folk;Eurodance;Dream;Southern Rock;Comedy;Cult;Gangsta;Top 40;Christian Rap;\
Pop/Funk;Jungle;Native US;Cabaret;New Wave;Psychadelic;Rave;Showtunes;Trailer;Lo-Fi;Tribal;\
Acid Punk;Acid Jazz;Polka;Retro;Musical;Rock & Roll;Hard Rock;Folk;Folk-Rock;National Folk;\
Swing;Fast Fusion;Bebob;Latin;Revival;Celtic;Bluegrass;Avantgarde;Gothic Rock;\
Progressive Rock;Psychedelic Rock;Symphonic Rock;Slow Rock;Big Band;Chorus;Easy Listening;\
Acoustic;Humour;Speech;Chanson;Opera;Chamber Music;Sonata;Symphony;Booty Bass;Primus;\
Porn Groove;Satire;Slow Jam;Club;Tango;Samba;Folklore;Ballad;Power Ballad;Rhythmic Soul;\
Freestyle;Duet;Punk Rock;Drum Solo;A capella;Euro-House;Dance Hall";

/// "(17)" and "17" stand for "Rock".
pub fn genre(value: &str) -> String {
    let number = value.trim_start_matches('(');
    let (number, rest) = number.split_once(')').unwrap_or((number, ""));
    if !rest.is_empty() {
        return rest.to_owned();
    }
    let index = number.parse::<usize>().ok();
    let name = index.and_then(|n| GENRES.split(';').nth(n));
    name.unwrap_or(value).to_owned()
}

/// The 128 bytes at the end of old MP3 files.
pub fn id3v1(general: &mut Stream, tag: &[u8]) -> bool {
    if tag.len() != 128 || !tag.starts_with(b"TAG") {
        return false;
    }
    let mut fill = |name: &'static str, value: String| general.set_new(name, value);
    fill("Title", text(&tag[3..33]));
    fill("Performer", text(&tag[33..63]));
    fill("Album", text(&tag[63..93]));
    fill("Recorded_Date", text(&tag[93..97]));
    fill("Comment", text(&tag[97..127]));
    if tag[125] == 0 && tag[126] != 0 {
        fill("Track/Position", tag[126].to_string());
    }
    if tag[127] != 255 {
        fill("Genre", genre(&tag[127].to_string()));
    }
    true
}

/// Tags at the end of the file, as Monkey's Audio and WavPack have them. Gives the place
/// where the sound ends.
pub fn at_end(source: &Source, report: &mut Report) -> u64 {
    let mut end = source.len();
    let mut old = None;
    if let Some(start) = end.checked_sub(128)
        && source.read(start, 3) == b"TAG"
    {
        old = Some(source.read(start, 128));
        end = start;
    }
    if let Some(start) = end.checked_sub(32)
        && let foot = source.read(start, 32)
        && foot.starts_with(b"APETAGEX")
        && let (Some(size), Some(flags)) = (le32(&foot, 12), le32(&foot, 20))
        && let Some(items) = end.checked_sub(size.into())
        && size >= 32
    {
        let _ = ape(report, &source.read(items, u64::from(size) - 32));
        let head = if flags & 1 << 31 != 0 { 32 } else { 0 };
        end = items.saturating_sub(head);
    }
    // The newer tag wins: it has room for whole names.
    if let Some(old) = old {
        id3v1(report.general_mut(), &old);
    }
    end
}

fn ape(report: &mut Report, items: &[u8]) -> Option<()> {
    let mut at = 0;
    while let (Some(size), Some(flags)) = (le32(items, at), le32(items, at + 4)) {
        let rest = items.get(at + 8..)?;
        let split = rest.iter().position(|&b| b == 0)?;
        let name = text(&rest[..split]);
        let content = rest.get(split + 1..(split + 1).checked_add(size as usize)?)?;
        at += 8 + split + 1 + content.len();
        if flags >> 1 & 3 == 0 {
            // Several values have an empty character between them.
            let value = String::from_utf8_lossy(content).replace('\0', " / ");
            set(report.general_mut(), &name, &value);
        } else if let Some(kind) = name.to_lowercase().strip_prefix("cover art (") {
            // The name of the picture file comes first.
            let split = content.iter().position(|&b| b == 0)?;
            let kind = match kind {
                "front)" => "Cover",
                "back)" => "Cover (back)",
                _ => "Picture",
            };
            cover(report, &content[split + 1..], kind, "", "APE tag");
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genres_by_number() {
        assert_eq!(genre("(17)"), "Rock");
        assert_eq!(genre("17"), "Rock");
        assert_eq!(genre("(4)Eurodisco"), "Eurodisco");
        assert_eq!(genre("Own style"), "Own style");
    }

    #[test]
    fn base64_with_padding() {
        assert_eq!(base64("aGVsbG8=").as_deref(), Some(&b"hello"[..]));
        assert_eq!(base64("a*"), None);
    }

    #[test]
    fn utf16_text_frames() {
        let mut report = Report::new("a.mp3".as_ref());
        let mut tag = b"ID3\x03\0\0\0\0\0\0TIT2\0\0\0\x07\0\0\x01\xFF\xFE".to_vec();
        tag.extend([0x42, 0x01, b'o', 0]);
        id3v2(&mut report, &tag).unwrap();
        assert_eq!(report.general().get("Title"), Some("ło"));
    }
}
