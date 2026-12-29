//! The most important facts of each stream, in few lines.

use mediarust_core::{Kind, Report, Stream};

pub struct Card {
    pub title: String,
    /// "AVC High@L3 · 640 × 360 (16:9) · 25.000 FPS"
    pub headline: String,
    pub rows: Vec<(String, String)>,
}

pub fn cards(report: &Report) -> Vec<Card> {
    let streams = report.titles().into_iter().zip(&report.streams);
    streams.map(|(title, s)| card(title, s)).collect()
}

/// The columns after the name in the table of a folder, see `cells`.
pub const COLUMNS: [&str; 6] = ["Format", "Picture", "Audio", "Bit rate", "Length", "Size"];

/// A short text for the table, and the number to sort by if there is one.
#[derive(Default)]
pub struct Cell {
    pub text: String,
    pub number: Option<f64>,
}

pub fn cells(report: &Report) -> [Cell; COLUMNS.len()] {
    let general = report.general();
    let format = general.get("Format").unwrap_or_default();
    let shown = |name: &str, number: &str| Cell {
        text: general.get(name).unwrap_or_default().to_owned(),
        number: general.number(number),
    };
    // In music, images are only covers.
    let images = report
        .of(Kind::Image)
        .filter(|_| report.count(Kind::Audio) == 0);
    let picture = report.of(Kind::Video).chain(images).next();
    let picture = picture.map(|s| {
        // The format of a photo is already in the first column.
        let name = s.get("Format").filter(|name| *name != format);
        let parts = [name.map(str::to_owned), size(s)];
        Cell {
            text: parts.into_iter().flatten().collect::<Vec<_>>().join(" · "),
            number: s
                .number("Width")
                .zip(s.number("Height"))
                .map(|(w, h)| w * h),
        }
    });
    let audio = report.of(Kind::Audio).next().map(|s| {
        let name = s.get("Format").filter(|name| *name != format);
        let rate = s.get("SamplingRate/String").filter(|_| name.is_none());
        let parts = [name, s.get("Channel(s)/String"), rate];
        let mut text = parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let more = report.count(Kind::Audio) - 1;
        if more > 0 {
            text += &format!(" (+{more})");
        }
        Cell { text, number: None }
    });
    let length = general.number("Duration");
    [
        shown("Format", ""),
        picture.unwrap_or_default(),
        audio.unwrap_or_default(),
        shown("OverallBitRate/String", "OverallBitRate"),
        Cell {
            text: length.map(clock).unwrap_or_default(),
            number: length,
        },
        shown("FileSize/String", "FileSize"),
    ]
}

/// "3:05" or "1:02:03"
fn clock(ms: f64) -> String {
    let seconds = (ms / 1000.0).round() as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

fn size(s: &Stream) -> Option<String> {
    Some(format!("{} × {}", s.get("Width")?, s.get("Height")?))
}

fn card(title: String, s: &Stream) -> Card {
    let facts: &[&str] = match s.kind {
        Kind::General => &[
            "Format",
            "FileSize/String",
            "Duration/String",
            "OverallBitRate/String",
        ],
        Kind::Video => &[
            "FrameRate/String",
            "BitRate/String",
            "BitDepth/String",
            "ScanType/String",
            "HDR_Format_Commercial",
        ],
        Kind::Audio => &[
            "Channel(s)/String",
            "SamplingRate/String",
            "BitDepth/String",
            "BitRate/String",
        ],
        Kind::Text => &["Events_Total"],
        Kind::Image => &["BitDepth/String", "Compression_Mode/String"],
        Kind::Menu => &[],
    };
    let mut headline = Vec::new();
    if s.kind != Kind::General {
        headline.extend(format_name(s));
        headline.extend(picture_size(s));
    }
    for name in facts {
        match (*name, s.get(name)) {
            (_, None) => {}
            ("Events_Total", Some(count)) => headline.push(format!("{count} lines of dialogue")),
            (_, Some(value)) => headline.push(value.to_owned()),
        }
    }
    if s.is("Forced", "Yes") {
        headline.push("forced".to_owned());
    }
    let names = [
        ("Title", "Title"),
        ("Language/String", "Language"),
        ("Performer", "Performer"),
        ("Album", "Album"),
        ("Track/Position", "Track"),
        ("Genre", "Genre"),
        ("Recorded_Date", "Date"),
        ("Recorded_Location", "Place"),
        ("Encoded_Hardware/String", "Camera"),
        ("Description", "Description"),
        ("Comment", "Comment"),
        ("Rotation/String", "Rotation"),
        ("Type", "Type"),
        ("Encoded_Application", "Written with"),
    ];
    let rows = names.iter().filter_map(|(name, label)| {
        let value = s.get(name)?;
        Some(((*label).to_owned(), value.to_owned()))
    });
    let mut rows: Vec<_> = rows.collect();
    // "1/125 s · f/4.0 · ISO 160 · 5 mm"
    let exposure = [
        ("ShutterSpeed_Time", ""),
        ("IrisFNumber", ""),
        ("ISOSensitivity", "ISO "),
        ("LensZoomActualFocalLength", ""),
    ];
    let exposure = exposure.iter().filter_map(|(name, before)| {
        let extra = s.extras.iter().find(|e| e.name == *name)?;
        Some(format!("{before}{}", extra.shown.as_ref()?.1))
    });
    let exposure: Vec<String> = exposure.collect();
    if !exposure.is_empty() {
        rows.push(("Exposure".to_owned(), exposure.join(" · ")));
    }
    if s.kind == Kind::Menu {
        // Chapters have their times as names.
        let chapters = s.extras.iter().filter(|e| e.name.contains(':'));
        rows.extend(chapters.map(|e| (e.name.clone(), e.value.clone())));
    }
    Card {
        title,
        headline: headline.join(" · "),
        rows,
    }
}

fn format_name(s: &Stream) -> Option<String> {
    let name = s
        .get("Format_Commercial_IfAny")
        .or_else(|| s.get("Format"))?;
    let profile = s.get("Format_Profile").filter(|_| s.kind == Kind::Video);
    Some(match (profile, s.get("Format_Level")) {
        (Some(profile), Some(level)) => format!("{name} {profile}@L{level}"),
        (Some(profile), None) => format!("{name} {profile}"),
        _ => name.to_owned(),
    })
}

fn picture_size(s: &Stream) -> Option<String> {
    let size = size(s)?;
    Some(match s.get("DisplayAspectRatio/String") {
        Some(shape) if s.kind == Kind::Video => format!("{size} ({shape})"),
        _ => size,
    })
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn lengths_are_short() {
        assert_eq!(clock(400.0), "0:00");
        assert_eq!(clock(185_000.0), "3:05");
        assert_eq!(clock(3_723_000.0), "1:02:03");
    }
}
