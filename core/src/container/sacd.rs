//! Images of SACDs. Only the lists at the start of the disc are read, never the sound.
//! The layout is that of the "Scarlet Book".

use super::lossless::dsd_name;
use crate::bits::{be16, be32, latin1};
use crate::codec::default_layout;
use crate::format::{self, whole};
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use crate::tags;

const SECTOR: u64 = 2048;
/// Real lists have less than 100 sectors.
const MAX_LIST: u16 = 256;
/// Parts of a second in the times on the disc.
const FRAMES: f64 = 75.0;
const RATE: u64 = 64 * 44_100;

/// Some programs save sectors with their 12 bytes of header and 4 of checksum.
struct Disc<'a> {
    source: &'a Source,
    raw: bool,
}

impl Disc<'_> {
    fn sectors(&self, start: u32, count: u16) -> Vec<u8> {
        let start = u64::from(start);
        if !self.raw {
            return self.source.read(start * SECTOR, u64::from(count) * SECTOR);
        }
        let sectors = (start..start + u64::from(count)).map(|n| {
            let place = n * (SECTOR + 16) + 12;
            self.source.read(place, SECTOR)
        });
        sectors.collect::<Vec<_>>().concat()
    }
}

/// One of the two versions of the music: stereo, or with more channels.
struct Area {
    audio: Stream,
    tracks: Vec<(String, String)>,
}

pub fn parse(source: &Source, report: &mut Report) -> Option<()> {
    let (disc, main) = [false, true].into_iter().find_map(|raw| {
        let disc = Disc { source, raw };
        // The list is there three times.
        let mut copies = [510, 520, 530].into_iter();
        let main = copies.find_map(|at| {
            let main = disc.sectors(at, 9);
            main.starts_with(b"SACDMTOC").then_some(main)
        })?;
        Some((disc, main))
    })?;

    let general = report.general_mut();
    general.set("Format", "SACD");
    general.set(
        "Format_Version",
        format!("{}.{}", main.get(8)?, main.get(9)?),
    );
    let _ = album(general, &main);
    let performer = general.get("Performer").unwrap_or_default().to_owned();

    // Where the list of an area is, where its copy is, and its size.
    let areas = [(64, 68, 84), (72, 76, 86)];
    let areas = areas.iter().filter_map(|(first, second, size)| {
        let count = be16(&main, *size)?.min(MAX_LIST);
        let mut places = [be32(&main, *first)?, be32(&main, *second)?].into_iter();
        places.find_map(|at| area(&disc.sectors(at, count), &performer))
    });
    let areas: Vec<Area> = areas.collect();
    let mut menus = Vec::new();
    for area in areas {
        let channels = area.audio.get("Channel(s)").unwrap_or_default();
        let mut menu = Stream::new(Kind::Menu);
        let title = if channels == "2" {
            "Stereo"
        } else {
            "Multichannel"
        };
        menu.set("Title", title);
        for (time, name) in &area.tracks {
            menu.extra(time, name);
        }
        if !area.tracks.is_empty() {
            menus.push(menu);
        }
        report.push(area.audio);
    }
    for menu in menus {
        report.push(menu);
    }
    Some(())
}

/// Text at `at`, up to a zero.
fn text(bytes: &[u8], at: usize, charset: u8) -> Option<String> {
    let rest = bytes.get(at..)?;
    let text = rest.split(|&b| b == 0).next()?;
    // Asian character sets need large tables. No text is better than a wrong one.
    if !western(charset) && !text.is_ascii() {
        return None;
    }
    let text = latin1(text);
    // Lines are for the small displays of players.
    let words: Vec<&str> = text.split(|c: char| c.is_control()).collect();
    let text = words.join(" ").trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn western(charset: u8) -> bool {
    !(3..=6).contains(&(charset & 7))
}

/// The character set of the text to show, and its place in the list of languages.
fn language(bytes: &[u8], count_at: usize, list_at: usize, max: u8) -> (usize, u8) {
    let count = bytes.get(count_at).map_or(0, |&n| n.min(max));
    let sets = (0..usize::from(count)).filter_map(|n| Some((n, *bytes.get(list_at + n * 4 + 2)?)));
    let sets: Vec<(usize, u8)> = sets.collect();
    let readable = sets.iter().find(|(_, set)| western(*set));
    readable.or(sets.first()).copied().unwrap_or((0, 0))
}

fn album(general: &mut Stream, main: &[u8]) -> Option<()> {
    let (discs, number) = (be16(main, 16)?, be16(main, 18)?);
    if discs > 1 {
        general.set("Part/Position", number);
        general.set("Part/Position_Total", discs);
    }
    let catalog = |at: usize| main.get(at..at + 16).and_then(|b| text(b, 0, 1));
    let catalog = catalog(88).or_else(|| catalog(24));
    general.set("CatalogNumber", catalog.unwrap_or_default());
    // Four for the disc, four for the album. Each has a table number and a genre.
    for at in (104..120).step_by(4).chain((40..56).step_by(4)) {
        if main.get(at) == Some(&1) {
            let genre = GENRES.get(usize::from(*main.get(at + 3)?));
            tags::set(general, "GENRE", genre.unwrap_or(&""));
        }
    }
    let (year, month, day) = (be16(main, 120)?, *main.get(122)?, *main.get(123)?);
    if year > 0 {
        general.set("Mastered_Date", format!("{year:04}-{month:02}-{day:02}"));
    }

    let (index, charset) = language(main, 128, 136, 8);
    let start = (index + 1) * SECTOR as usize;
    let page = main.get(start..start + SECTOR as usize)?;
    if !page.starts_with(b"SACDText") {
        return None;
    }
    let find = |at: usize| match be16(page, at)? {
        0 => None,
        place => text(page, place.into(), charset),
    };
    // The album can have more than one disc, and these their own names.
    let (album, disc) = (find(16), find(32));
    if let (Some(album), Some(disc)) = (&album, &disc)
        && album != disc
    {
        general.set("Part", disc);
    }
    general.set("Album", album.or(disc).unwrap_or_default());
    for (name, at) in [("Performer", 18), ("Publisher", 20), ("Copyright", 22)] {
        let value = find(at).or_else(|| find(at + 16));
        general.set(name, value.unwrap_or_default());
    }
    Some(())
}

fn milliseconds(bytes: &[u8], at: usize) -> Option<f64> {
    let [minutes, seconds, frames] = *bytes.get(at..at + 3)?.as_array()?;
    let seconds = f64::from(minutes) * 60.0 + f64::from(seconds);
    Some((seconds + f64::from(frames) / FRAMES) * 1000.0)
}

fn area(list: &[u8], performer: &str) -> Option<Area> {
    if !list.starts_with(b"TWOCHTOC") && !list.starts_with(b"MULCHTOC") {
        return None;
    }
    let mut s = Stream::new(Kind::Audio);
    let packed = list.get(21)? & 15 == 0;
    s.set("Format", if packed { "DST" } else { "DSD" });
    s.set("Format_Commercial_IfAny", dsd_name(RATE));
    let channels = u32::from(*list.get(32)?);
    s.set("Channel(s)", channels);
    if channels == 5 {
        s.set("ChannelPositions", "Front: L C R, Side: L R");
        s.set("ChannelLayout", "L R C Ls Rs");
    }
    default_layout(&mut s, channels);
    s.set("SamplingRate", RATE);
    s.set("Compression_Mode", "Lossless");
    if !packed {
        s.set("BitRate", RATE * u64::from(channels));
    }
    let length = milliseconds(list, 64)?;
    if length > 0.0 {
        s.set("Duration", whole(length));
        s.set("SamplingCount", whole(length * RATE as f64 / 1000.0));
    }
    let (first, last) = (be32(list, 72)?, be32(list, 76)?);
    if let Some(count) = last.checked_sub(first) {
        s.set("StreamSize", (u64::from(count) + 1) * SECTOR);
    }

    let count = usize::from(*list.get(69)?);
    let (index, charset) = language(list, 80, 88, 10);
    let pages = |name: &'static [u8]| {
        let starts = (0..list.len()).step_by(SECTOR as usize);
        let pages = starts.map(|at| &list[at..]);
        pages.filter(move |page| page.starts_with(name))
    };
    let names = pages(b"SACDTTxt").nth(index);
    let times = pages(b"SACDTRL2").next();
    let track = |n: usize| {
        let start = milliseconds(times?, 8 + n * 4)?;
        let (title, artist) = names.map(|p| track_text(p, n, charset)).unwrap_or_default();
        let mut name = title.unwrap_or_else(|| format!("Track {}", n + 1));
        // Only where it says more than the artist of the album.
        if let Some(artist) = artist.filter(|artist| artist != performer) {
            name = format!("{name} / {artist}");
        }
        Some((format::clock(start), name))
    };
    Some(Area {
        audio: s,
        tracks: (0..count).map_while(track).collect(),
    })
}

/// Title and performer.
fn track_text(page: &[u8], track: usize, charset: u8) -> (Option<String>, Option<String>) {
    let (mut title, mut performer) = (None, None);
    let mut read = || {
        let mut at = usize::from(be16(page, 8 + track * 2).filter(|&at| at > 0)?);
        let count = *page.get(at)?;
        at += 4;
        for _ in 0..count {
            let value = text(page, at + 2, charset);
            match page.get(at)? {
                1 => title = value,
                2 => performer = value,
                _ => {}
            }
            // Zeros fill the space up to the next text.
            let rest = page.get(at + 2..)?;
            let end = rest.iter().position(|&b| b == 0)?;
            let next = rest[end..].iter().position(|&b| b != 0)?;
            at += 2 + end + next;
        }
        Some(())
    };
    let _ = read();
    (title, performer)
}

const GENRES: [&str; 30] = [
    "",
    "",
    "Adult Contemporary",
    "Alternative Rock",
    "Children's Music",
    "Classical",
    "Contemporary Christian",
    "Country",
    "Dance",
    "Easy Listening",
    "Erotic",
    "Folk",
    "Gospel",
    "Hip Hop",
    "Jazz",
    "Latin",
    "Musical",
    "New Age",
    "Opera",
    "Operetta",
    "Pop",
    "Rap",
    "Reggae",
    "Rock",
    "Rhythm & Blues",
    "Sound Effects",
    "Soundtrack",
    "Spoken Word",
    "World Music",
    "Blues",
];
