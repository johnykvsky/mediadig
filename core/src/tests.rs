//! Whole files, made by hand, so that no other program is needed. The comparison with
//! MediaInfo on real files is `make compare`.

use super::*;

fn read_bytes(name: &str, bytes: &[u8]) -> Report {
    read(Path::new(name), &Source::memory(bytes.to_vec()), None)
}

fn chunk(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = name.to_vec();
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

fn wav() -> Vec<u8> {
    let mut format = vec![1, 0, 2, 0];
    format.extend(44_100u32.to_le_bytes());
    format.extend(176_400u32.to_le_bytes());
    format.extend([4, 0, 16, 0]);
    let mut list = b"INFO".to_vec();
    list.extend(chunk(b"INAM", b"A title\0"));
    let parts = [
        b"WAVE".to_vec(),
        chunk(b"fmt ", &format),
        chunk(b"LIST", &list),
        chunk(b"data", &vec![0; 176_400 * 2]),
    ];
    chunk(b"RIFF", &parts.concat())
}

fn mp4_box(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32 + 8).to_be_bytes().to_vec();
    out.extend(name);
    out.extend(body);
    out
}

fn numbers(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// A film without a codec setup: 50 frames of 100 bytes at 25 per second, turned by 90°.
fn mp4() -> Vec<u8> {
    let mut entry = vec![0; 78];
    entry[24..28].copy_from_slice(&[7, 128, 4, 56]);
    let description = [numbers(&[0, 1]), mp4_box(b"avc1", &entry)].concat();
    let table = [
        mp4_box(b"stsd", &description),
        mp4_box(b"stts", &numbers(&[0, 1, 50, 40])),
        mp4_box(b"stsz", &numbers(&[0, 100, 50])),
        mp4_box(b"stsc", &numbers(&[0, 1, 1, 50, 1])),
        mp4_box(b"stco", &numbers(&[0, 1, 32])),
    ];
    let table = mp4_box(b"minf", &mp4_box(b"stbl", &table.concat()));
    let handler = [numbers(&[0, 0]), b"vide".to_vec(), vec![0; 13]].concat();
    let mut language = numbers(&[0, 0, 0, 1000, 2000]);
    // "pol"
    language.extend([0x41, 0xEC, 0, 0]);
    let media = [
        mp4_box(b"mdhd", &language),
        mp4_box(b"hdlr", &handler),
        table,
    ];
    let mut head = numbers(&[1, 0, 0, 1, 0, 2000, 0, 0, 0, 0]);
    head.extend(numbers(&[
        0,
        0x1_0000,
        0,
        0xFFFF_0000,
        0,
        0,
        0,
        0,
        0x4000_0000,
    ]));
    head.extend([0; 8]);
    let track = [mp4_box(b"tkhd", &head), mp4_box(b"mdia", &media.concat())];
    let movie = [
        mp4_box(b"mvhd", &numbers(&[0, 0, 0, 1000, 2000])),
        mp4_box(b"trak", &track.concat()),
    ];
    [
        mp4_box(b"ftyp", b"isom\0\0\0\0isom"),
        mp4_box(b"mdat", &[0; 5000]),
        mp4_box(b"moov", &movie.concat()),
    ]
    .concat()
}

fn ebml(id: &[u8], body: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend((body.len() as u32 | 0x1000_0000).to_be_bytes());
    out.extend(body);
    out
}

fn mkv() -> Vec<u8> {
    let info = [
        ebml(&[0x2A, 0xD7, 0xB1], &1_000_000u32.to_be_bytes()),
        ebml(&[0x44, 0x89], &2500f64.to_be_bytes()),
        ebml(&[0x7B, 0xA9], "Zażółć".as_bytes()),
    ];
    let size = [ebml(&[0xB0], &[2, 128]), ebml(&[0xBA], &[1, 104])];
    let track = [
        ebml(&[0xD7], &[1]),
        ebml(&[0x73, 0xC5], &[9]),
        ebml(&[0x83], &[1]),
        ebml(&[0x86], b"V_VP8"),
        ebml(&[0x23, 0xE3, 0x83], &40_000_000u32.to_be_bytes()),
        ebml(&[0xE0], &size.concat()),
    ];
    let display = [ebml(&[0x85], b"Start"), ebml(&[0x43, 0x7C], b"eng")];
    let atom = [ebml(&[0x91], &[0]), ebml(&[0x80], &display.concat())];
    let edition = ebml(&[0x45, 0xB9], &ebml(&[0xB6], &atom.concat()));
    let block = [0x81, 0, 0, 0x80, 0x10, 0, 0, 0x9D, 1, 0x2A, 128, 2, 104, 1];
    let segment = [
        ebml(&[0x15, 0x49, 0xA9, 0x66], &info.concat()),
        ebml(&[0x16, 0x54, 0xAE, 0x6B], &ebml(&[0xAE], &track.concat())),
        ebml(&[0x10, 0x43, 0xA7, 0x70], &edition),
        ebml(&[0x1F, 0x43, 0xB6, 0x75], &ebml(&[0xA3], &block)),
    ];
    [
        ebml(&[0x1A, 0x45, 0xDF, 0xA3], &ebml(&[0x42, 0x82], b"matroska")),
        ebml(&[0x18, 0x53, 0x80, 0x67], &segment.concat()),
    ]
    .concat()
}

/// 200 frames of silence with an ID3v2 title and an ID3v1 artist.
fn mp3() -> Vec<u8> {
    let mut bytes = b"ID3\x03\0\0\0\0\0\x0FTIT2\0\0\0\x05\0\0\0Song".to_vec();
    for _ in 0..200 {
        let start = bytes.len();
        bytes.extend([0xFF, 0xFB, 0x90, 0x64]);
        bytes.resize(start + 417, 0);
    }
    let mut tag = b"TAG".to_vec();
    tag.resize(33, 0);
    tag.extend(b"Band");
    tag.resize(127, 0);
    tag.push(17);
    bytes.extend(tag);
    bytes
}

/// A picture without content but with the data of a camera, in the byte order of Intel.
fn photo() -> Vec<u8> {
    let entry = |tag: u16, kind: u16, count: u32, value: u32| {
        let head = [tag.to_le_bytes(), kind.to_le_bytes()].concat();
        [head, count.to_le_bytes().into(), value.to_le_bytes().into()].concat()
    };
    // The values start after the two tables: 8 + 2 + 4 * 12 + 4 + 2 + 2 * 12 + 4.
    let values = 92;
    let mut tiff = b"II*\0\x08\0\0\0\x04\0".to_vec();
    tiff.extend(entry(0x010F, 2, 6, values));
    tiff.extend(entry(0x0110, 2, 9, values + 6));
    tiff.extend(entry(0x0112, 3, 1, 6));
    tiff.extend(entry(0x8769, 4, 1, 62));
    tiff.extend([0, 0, 0, 0, 2, 0]);
    tiff.extend(entry(0x829A, 5, 1, values + 15));
    tiff.extend(entry(0x9003, 2, 20, values + 23));
    tiff.extend([0; 4]);
    tiff.extend(b"Canon\0Canon X1\0\x01\0\0\0\x7D\0\0\x002024:05:06 07:08:09\0");
    let segment = |marker: u8, body: &[u8]| {
        let len = (body.len() as u16 + 2).to_be_bytes();
        [&[0xFF, marker][..], &len, body].concat()
    };
    [
        vec![0xFF, 0xD8],
        segment(0xE1, &[b"Exif\0\0", &tiff[..]].concat()),
        segment(0xC0, &[8, 0, 20, 0, 30, 1, 1, 0x11, 0]),
    ]
    .concat()
}

/// Two packets of AC-3 with the header of a DVD, and the start of a DVD's navigation.
fn vob() -> Vec<u8> {
    let mut bytes = vec![0, 0, 1, 0xBA, 0x44, 0, 4, 0, 4, 1, 0, 0, 3, 0xF8];
    for time in [0u8, 0x20] {
        // 192 kb/s with two channels: frames of 768 bytes.
        let mut frame = vec![0x0B, 0x77, 0, 0, 0x14, 0x40, 0x43, 0xE0];
        frame.resize(768, 0);
        let stamp = [0x21, 0, 1, time, 1];
        let head = [&[0x81, 0x80, 5][..], &stamp, &[0x80, 1, 0, 1]].concat();
        let len = (head.len() + frame.len()) as u16;
        bytes.extend([0, 0, 1, 0xBD]);
        bytes.extend(len.to_be_bytes());
        bytes.extend([head, frame].concat());
    }
    bytes.extend([0, 0, 1, 0xBF, 3, 0xD4]);
    bytes.extend([0; 980]);
    bytes
}

fn ape_tag(items: &[(&str, &str)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, value) in items {
        body.extend((value.len() as u32).to_le_bytes());
        body.extend([0; 4]);
        body.extend([name.as_bytes(), b"\0", value.as_bytes()].concat());
    }
    let mut foot = b"APETAGEX".to_vec();
    for number in [2000, body.len() as u32 + 32, items.len() as u32, 0, 0, 0] {
        foot.extend(number.to_le_bytes());
    }
    [body, foot].concat()
}

/// Version 3.99 of Monkey's Audio: two whole blocks and 100 samples.
fn ape() -> Vec<u8> {
    let mut bytes = b"MAC \x96\x0F\0\0\x34\0\0\0\x18\0\0\0".to_vec();
    bytes.resize(52, 0);
    bytes.extend([0xD0, 7, 0, 0]);
    for number in [44_000u32, 100, 3] {
        bytes.extend(number.to_le_bytes());
    }
    bytes.extend([16, 0, 2, 0]);
    bytes.extend(44_100u32.to_le_bytes());
    bytes.extend([1; 1000]);
    bytes.extend(ape_tag(&[("Title", "Łódź"), ("Artist", "A\0B")]));
    bytes
}

fn dsf() -> Vec<u8> {
    let mut bytes = b"DSD ".to_vec();
    for number in [28u64, 92 + 8192, 0] {
        bytes.extend(number.to_le_bytes());
    }
    bytes.extend(b"fmt \x34\0\0\0\0\0\0\0");
    for number in [1u32, 0, 2, 2, 5_644_800, 1, 32_768, 0, 4096, 0] {
        bytes.extend(number.to_le_bytes());
    }
    bytes.extend(b"data\x0C\x20\0\0\0\0\0\0");
    bytes.extend([0x69; 8192]);
    bytes
}

/// A picture of two tiles, turned by 90 degrees.
fn heic() -> Vec<u8> {
    let item = |id: u16, kind: &[u8; 4]| {
        let ids = [[0, id as u8], [0, 0]].concat();
        mp4_box(b"infe", &[&[2, 0, 0, 0][..], &ids, kind, &[0]].concat())
    };
    let items = [item(1, b"hvc1"), item(2, b"hvc1"), item(3, b"grid")].concat();
    let size = |width, height| mp4_box(b"ispe", &numbers(&[0, width, height]));
    let shared = [size(512, 512), size(1000, 500), mp4_box(b"irot", &[3])].concat();
    let joined = [&[0; 7][..], &[3, 0, 1, 1, 1, 0, 2, 1, 1, 0, 3, 2, 2, 3]].concat();
    let properties = [mp4_box(b"ipco", &shared), mp4_box(b"ipma", &joined)].concat();
    // Offsets and lengths of four bytes; one part for each of the two tiles.
    let mut places = vec![0, 0, 0, 0, 0x44, 0, 0, 2];
    for id in [1, 2] {
        places.extend([0, id, 0, 0, 0, 1]);
        places.extend(numbers(&[8, 300]));
    }
    let connected = mp4_box(b"dimg", &[0, 3, 0, 2, 0, 1, 0, 2]);
    let handler = [numbers(&[0, 0]), b"pict".to_vec(), vec![0; 13]].concat();
    let meta = [
        vec![0; 4],
        mp4_box(b"hdlr", &handler),
        mp4_box(b"pitm", &[0, 0, 0, 0, 0, 3]),
        mp4_box(b"iinf", &[&[0, 0, 0, 0, 0, 3][..], &items].concat()),
        mp4_box(b"iloc", &places),
        mp4_box(b"iprp", &properties),
        mp4_box(b"iref", &[&[0; 4][..], &connected].concat()),
    ];
    [
        mp4_box(b"ftyp", b"heic\0\0\0\0mif1heic"),
        mp4_box(b"meta", &meta.concat()),
        mp4_box(b"mdat", &[0; 600]),
    ]
    .concat()
}

/// Two seconds of MP3 in Flash Video, without the table of details.
fn flv() -> Vec<u8> {
    let mut bytes = b"FLV\x01\x04\0\0\0\x09\0\0\0\0".to_vec();
    for time in [0u16, 1000, 2000] {
        let mut body = vec![0x2F, 0xFF, 0xFB, 0x90, 0x44];
        body.resize(418, 0);
        let mut tag = vec![8, 0, 1, 0xA2, 0];
        tag.extend(time.to_be_bytes());
        tag.extend([0; 4]);
        tag.extend(body);
        let len = tag.len() as u32;
        bytes.extend(tag);
        bytes.extend(len.to_be_bytes());
    }
    bytes
}

/// The start of an SACD with a compressed stereo area. `raw` sectors have 16 bytes more.
fn sacd(raw: bool) -> Vec<u8> {
    fn put(page: &mut [u8], at: usize, bytes: &[u8]) {
        page[at..at + bytes.len()].copy_from_slice(bytes);
    }
    let page = |name: &[u8]| {
        let mut page = vec![0; 2048];
        put(&mut page, 0, name);
        page
    };
    let mut main = page(b"SACDMTOC\x01\x14");
    put(&mut main, 16, &[0, 2, 0, 1]);
    put(&mut main, 40, &[1, 0, 0, 14]);
    put(&mut main, 64, &544u32.to_be_bytes());
    put(&mut main, 84, &[0, 4]);
    put(&mut main, 88, b"ABC 123         ");
    put(&mut main, 120, &[7, 0xD3, 5, 6]);
    // Japanese first, then English.
    put(&mut main, 128, &[2]);
    put(&mut main, 136, b"ja\x03\0en\x02\0");
    let mut japanese = page(b"SACDText");
    put(&mut japanese, 16, &[0, 64]);
    put(&mut japanese, 64, &[0x83, 0x41]);
    let mut english = page(b"SACDText");
    put(&mut english, 16, &[0, 64, 0, 80]);
    put(&mut english, 64, b"Caf\xE9");
    put(&mut english, 80, b"Band");

    let mut area = page(b"TWOCHTOC\x01\x14\0\x04");
    put(&mut area, 20, &[4, 0]);
    put(&mut area, 32, &[2]);
    put(&mut area, 64, &[4, 10, 15, 0, 0, 2]);
    put(&mut area, 72, &[0, 0, 3, 0, 0, 0, 3, 99]);
    put(&mut area, 80, &[1]);
    put(&mut area, 88, b"en\x02\0");
    let mut names = page(b"SACDTTxt\0\x40\0\x60");
    put(
        &mut names,
        64,
        b"\x02\0\0\0\x01\x20One\0\0\0\x02\x20Guest\0",
    );
    put(&mut names, 96, b"\x02\0\0\0\x01\x20Two\0\0\0\x02\x20Band\0");
    let mut times = page(b"SACDTRL2");
    put(&mut times, 8, &[0, 2, 0, 0, 2, 3, 15, 0]);

    let mut disc = vec![vec![0; 2048]; 548];
    disc[510] = main;
    disc[511] = japanese;
    disc[512] = english;
    disc[544] = area;
    disc[545] = names;
    disc[546] = page(b"SACDTRL1");
    disc[547] = times;
    if raw {
        let sector = |page: Vec<u8>| [vec![0; 12], page, vec![0; 4]].concat();
        disc = disc.into_iter().map(sector).collect();
    }
    disc.concat()
}

const IDX: &str = "# VobSub index file, v7\nsize: 720x576\nid: pl, index: 0\n\
    timestamp: 00:00:01:500, filepos: 000000000\ntimestamp: 00:00:03:000, filepos: 000000800\n";

const SRT: &str =
    "1\n00:00:01,000 --> 00:00:02,500\nOne\n\n2\n00:00:03,000 --> 00:00:04,000\nTwo\n";

#[test]
fn wave_files() {
    let report = read_bytes("a.wav", &wav());
    let (general, audio) = (report.general(), &report.streams[1]);
    assert_eq!(general.get("Format"), Some("Wave"));
    assert_eq!(general.get("Title"), Some("A title"));
    assert_eq!(audio.get("Duration"), Some("2000"));
    assert_eq!(audio.get("SamplingRate/String"), Some("44.1 kHz"));
    assert_eq!(audio.get("BitRate/String"), Some("1 411.2 kb/s"));
    assert_eq!(audio.get("Channel(s)/String"), Some("2 channels"));
}

#[test]
fn mp4_files() {
    let report = read_bytes("a.mp4", &mp4());
    let video = &report.streams[1];
    assert_eq!(report.general().get("IsStreamable"), Some("No"));
    for (field, value) in [
        ("Format", "AVC"),
        ("Width/String", "1 920 pixels"),
        ("DisplayAspectRatio/String", "16:9"),
        ("Rotation/String", "90°"),
        ("FrameRate", "25.000"),
        ("FrameRate_Mode/String", "Constant"),
        ("FrameCount", "50"),
        ("BitRate", "20000"),
        ("Duration/String", "2 s 0 ms"),
        ("Language/String", "Polish"),
    ] {
        assert_eq!(video.get(field), Some(value), "{field}");
    }
}

#[test]
fn matroska_files() {
    let report = read_bytes("a.mkv", &mkv());
    let (video, menu) = (&report.streams[1], &report.streams[2]);
    assert_eq!(report.general().get("Title"), Some("Zażółć"));
    assert_eq!(video.get("Format"), Some("VP8"));
    assert_eq!(video.get("Sampled_Width"), Some("640"));
    assert_eq!(video.get("FrameRate_Num"), Some("25"));
    assert_eq!(video.get("Duration"), Some("2500"));
    assert_eq!(menu.extras[0].name, "00:00:00.000");
    assert_eq!(menu.extras[0].value, "en:Start");
}

#[test]
fn mp3_files_with_both_tags() {
    let report = read_bytes("a.mp3", &mp3());
    let (general, audio) = (report.general(), &report.streams[1]);
    assert_eq!(general.get("Track"), Some("Song"));
    assert_eq!(general.get("Performer"), Some("Band"));
    assert_eq!(general.get("Genre"), Some("Rock"));
    assert_eq!(audio.get("BitRate_Mode/String"), Some("Constant"));
    assert_eq!(audio.get("Duration"), Some("5212"));
}

/// Frames of silence with 128 kb/s, without tags.
fn frames(count: usize) -> Vec<u8> {
    let mut frame = vec![0; 417];
    frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
    frame.repeat(count)
}

#[test]
fn mp3_frames_by_chance_are_no_music() {
    let format = |start: &[u8], count, end: &[u8]| {
        let bytes = [start, &[0; 5000], &frames(count), end].concat();
        let report = read_bytes("a", &bytes);
        report.general().get("Format").map(str::to_owned)
    };
    let end = [0; 5000];
    // As in an installer: two headers that fit, far from the start.
    assert_eq!(format(b"", 2, &end), None);
    // Programs and archives can even have many.
    for start in [&b"MZ\x90\0"[..], b"\x7FELF", b"PK\x03\x04"] {
        assert_eq!(format(start, 20, &end), None);
    }
}

#[test]
fn mp3_files_with_other_bytes_first() {
    let junk = [0; 5000];
    let music = |bytes: &[u8]| read_bytes("a.mp3", bytes).count(Kind::Audio) == 1;
    assert!(music(&[&junk[..], &frames(20), &junk].concat()));
    // A short one, up to the end of the file.
    assert!(music(&[&junk[..], &frames(3)].concat()));
    // A chance pair does not hide the music after it.
    assert!(music(&[&junk[..], &frames(2), &junk, &frames(20)].concat()));
    // Without other bytes two frames are enough.
    assert!(music(&[&frames(2)[..], &junk].concat()));
}

#[test]
fn subtitle_files() {
    let report = read_bytes("a.srt", SRT.as_bytes());
    let text = &report.streams[1];
    assert_eq!(text.get("Format"), Some("SubRip"));
    assert_eq!(text.get("Events_Total"), Some("2"));
    assert_eq!(text.get("Duration"), Some("3000"));
}

#[test]
fn photos_with_camera_data() {
    let report = read_bytes("a.jpg", &photo());
    let general = report.general();
    assert_eq!(general.get("Encoded_Hardware/String"), Some("Canon X1"));
    assert_eq!(general.get("Recorded_Date"), Some("2024-05-06 07:08:09"));
    let shown = |label: &str| {
        let lines = general.lines(false);
        let line = lines.into_iter().find(|l| l.label == label);
        line.map(|l| l.value)
    };
    assert_eq!(shown("Exposure time").as_deref(), Some("1/125 s"));
    assert_eq!(shown("Rotation").as_deref(), Some("90°"));
}

#[test]
fn dvd_files() {
    let report = read_bytes("a.vob", &vob());
    let (audio, menu) = (&report.streams[1], &report.streams[2]);
    assert_eq!(report.general().get("Format"), Some("MPEG-PS"));
    for (field, value) in [
        ("ID", "189-128"),
        ("Format", "AC-3"),
        ("Channel(s)", "2"),
        ("StreamSize", "1536"),
        ("Duration", "64"),
    ] {
        assert_eq!(audio.get(field), Some(value), "{field}");
    }
    assert_eq!(menu.get("Format"), Some("DVD-Video"));
}

#[test]
fn monkeys_audio_with_its_tags() {
    let report = read_bytes("a.ape", &ape());
    let (general, audio) = (report.general(), &report.streams[1]);
    assert_eq!(general.get("Track"), Some("Łódź"));
    assert_eq!(general.get("Performer"), Some("A / B"));
    assert_eq!(audio.get("Format_Version"), Some("3.990"));
    assert_eq!(audio.get("SamplingCount"), Some("88100"));
    // The tags are not sound.
    assert_eq!(audio.get("StreamSize"), Some("1076"));
}

#[test]
fn dsd_files() {
    let report = read_bytes("a.dsf", &dsf());
    let audio = &report.streams[1];
    assert_eq!(audio.get("Format_Commercial_IfAny"), Some("DSD128"));
    assert_eq!(audio.get("BitRate"), Some("11289600"));
    assert_eq!(audio.get("StreamSize"), Some("8192"));
}

#[test]
fn damaged_brand_lists_stay_short() {
    let brands: Vec<u8> = (0..5000)
        .flat_map(|n| format!("{n:04}").into_bytes())
        .collect();
    let file = [
        mp4_box(b"ftyp", &[b"isom\0\0\0\0", &brands[..]].concat()),
        mp4(),
    ]
    .concat();
    let report = read_bytes("a.mp4", &file);
    let shown = report
        .general()
        .get("CodecID_Compatible")
        .unwrap_or_default();
    assert!(shown.len() < 400, "{}", shown.len());
}

#[test]
fn heic_pictures_made_of_tiles() {
    let report = read_bytes("a.heic", &heic());
    // Only the whole picture, not its parts.
    assert_eq!(report.streams.len(), 2);
    let image = &report.streams[1];
    for (field, value) in [
        ("ID", "3"),
        ("Format", "HEVC"),
        ("Width", "1000"),
        ("Height", "500"),
        ("Rotation", "90.000"),
        ("StreamSize", "600"),
    ] {
        assert_eq!(image.get(field), Some(value), "{field}");
    }
    assert!(
        image
            .lines(false)
            .iter()
            .any(|l| l.label == "Tiles" && l.value == "2")
    );
}

#[test]
fn flash_video() {
    let report = read_bytes("a.flv", &flv());
    let audio = &report.streams[1];
    assert_eq!(report.general().get("Format"), Some("Flash Video"));
    assert_eq!(audio.get("Format"), Some("MPEG Audio"));
    assert_eq!(audio.get("SamplingRate"), Some("44100"));
}

#[test]
fn sacd_images() {
    for raw in [false, true] {
        let report = read_bytes("a.iso", &sacd(raw));
        let general = report.general();
        for (field, value) in [
            ("Format", "SACD"),
            ("Format_Version", "1.20"),
            ("Album", "Café"),
            ("Performer", "Band"),
            ("Genre", "Jazz"),
            ("CatalogNumber", "ABC 123"),
            ("Mastered_Date", "2003-05-06"),
            ("Part/Position", "1"),
            ("Part/Position_Total", "2"),
        ] {
            assert_eq!(general.get(field), Some(value), "{field}");
        }
        let (audio, menu) = (&report.streams[1], &report.streams[2]);
        for (field, value) in [
            ("Format", "DST"),
            ("Channel(s)", "2"),
            ("Duration", "250200"),
            ("StreamSize", "204800"),
        ] {
            assert_eq!(audio.get(field), Some(value), "{field}");
        }
        let tracks: Vec<_> = menu.extras.iter().map(|e| (&*e.name, &*e.value)).collect();
        // The artist is there only where it is not that of the album.
        let wanted = [("00:00:02.000", "One / Guest"), ("00:02:03.200", "Two")];
        assert_eq!(tracks, wanted);
    }
}

/// The lists are far from the start of the file, where the test for all formats does not come.
#[test]
fn damaged_sacd_lists_do_no_harm() {
    let file = sacd(false);
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = |limit: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize % limit
    };
    let pages = [510, 512, 544, 545, 547];
    for round in 0..400 {
        let mut bytes = file.clone();
        for _ in 0..1 + random(8) {
            let at = pages[random(pages.len())] * 2048 + 8 + random(130);
            bytes[at] = [0, 1, 0x7F, 0xFF, random(256) as u8][random(5)];
        }
        if round % 4 == 0 {
            bytes.truncate(510 * 2048 + random(38 * 2048));
        }
        let report = read_bytes("damaged.iso", &bytes);
        output::text(&report, true);
        output::json(&[report]);
    }
}

#[test]
fn vobsub_lists() {
    let report = read_bytes("a.idx", IDX.as_bytes());
    let text = &report.streams[1];
    assert_eq!(text.get("Language/String"), Some("Polish"));
    assert_eq!(text.get("Events_Total"), Some("2"));
    assert_eq!(text.get("Duration"), Some("1500"));
}

#[test]
fn unknown_and_empty_files_have_a_general_part_only() {
    for bytes in [&b""[..], b"x", b"some text\nmore text", &[0; 5000]] {
        let report = read_bytes("notes", bytes);
        assert_eq!(report.streams.len(), 1);
        assert_eq!(report.general().get("Format"), None);
        assert!(output::text(&report, true).contains("notes"));
    }
}

/// Every prefix and many changed bytes: nothing may panic, hang or fill the memory.
#[test]
fn damaged_files_do_no_harm() {
    let mut files = vec![wav()[..200].to_vec(), mp4(), mkv(), mp3(), SRT.into()];
    files.extend([photo(), vob(), ape(), dsf(), heic(), flv(), IDX.into()]);
    // More formats, if there is a folder with samples (`make samples`).
    if let Some(folder) = std::env::var_os("MEDIARUST_SAMPLES") {
        for path in files_below(Path::new(&folder)).unwrap() {
            let bytes = std::fs::read(path).unwrap();
            files.push(bytes[..bytes.len().min(400_000)].to_vec());
        }
    }
    // Each file has its own random numbers, so a failure comes back in the next run.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        while let Some(file) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            damage(file);
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(work);
        }
    });
}

fn damage(file: &[u8]) {
    let mut seed = 0x2545_F491_4F6C_DD1Du64 ^ file.len() as u64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    for round in 0..150 {
        let mut bytes = file.to_vec();
        if round % 3 == 0 {
            bytes.truncate(random() % file.len());
        } else {
            for _ in 0..1 + random() % 12 {
                // Headers are at the start and at the end.
                let near = random() % file.len().min(3000);
                let end = random() % 3 == 0;
                let at = if end { file.len() - 1 - near } else { near };
                let values = [0, 1, 0x7F, 0x80, 0xFF, random() as u8];
                bytes[at] = values[random() % values.len()];
            }
        }
        let report = read_bytes("damaged", &bytes);
        output::text(&report, true);
        output::json(&[report]);
    }
}

#[test]
fn folders_and_missing_files_are_errors() {
    let folder = tempfile::tempdir().unwrap();
    assert!(matches!(open(folder.path()), Err(Error::NotAFile(_))));
    let missing = folder.path().join("missing.mkv");
    let error = open(&missing).err().unwrap().to_string();
    assert!(error.contains("missing.mkv"), "{error}");
}

#[test]
fn folders_are_searched_in_order() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join("b")).unwrap();
    for name in ["c.wav", "a.wav", "b/x.wav"] {
        std::fs::write(folder.path().join(name), wav()).unwrap();
    }
    let files = files_below(folder.path()).unwrap();
    let names: Vec<_> = files
        .iter()
        .map(|f| f.strip_prefix(folder.path()).unwrap())
        .collect();
    assert_eq!(names, ["a.wav", "b/x.wav", "c.wav"].map(Path::new));
}
