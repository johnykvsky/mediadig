//! What cameras write into pictures.

use crate::bits::{be, le, text};
use crate::image;
use crate::model::{Kind, Report, Stream};

/// One entry of a table: number, type, how many values, and the values.
struct Entry<'a> {
    tag: u16,
    kind: u16,
    count: usize,
    bytes: &'a [u8],
}

struct Reader<'a> {
    bytes: &'a [u8],
    little: bool,
}

impl<'a> Reader<'a> {
    fn number(&self, bytes: &[u8], at: usize, len: usize) -> Option<u64> {
        match self.little {
            true => le(bytes, at, len),
            false => be(bytes, at, len),
        }
    }

    /// The entries of the table at `at`, and the place of the next table.
    fn table(&self, at: usize) -> Option<(Vec<Entry<'a>>, usize)> {
        let count = self.number(self.bytes, at, 2)? as usize;
        let mut entries = Vec::new();
        for index in 0..count {
            let row = at + 2 + index * 12;
            let kind = self.number(self.bytes, row + 2, 2)? as u16;
            let count = self.number(self.bytes, row + 4, 4)? as usize;
            let size = [0usize, 1, 1, 2, 4, 8, 1, 1, 2, 4, 8].get(usize::from(kind));
            let len = size.copied().unwrap_or(0).checked_mul(count)?;
            // Small values stand in the table itself.
            let start = match len {
                0..=4 => row + 8,
                _ => self.number(self.bytes, row + 8, 4)? as usize,
            };
            let end = start.checked_add(len);
            let Some(bytes) = end.and_then(|end| self.bytes.get(start..end)) else {
                continue;
            };
            entries.push(Entry {
                tag: self.number(self.bytes, row, 2)? as u16,
                kind,
                count,
                bytes,
            });
        }
        let next = self.number(self.bytes, at + 2 + count * 12, 4);
        Some((entries, next.unwrap_or(0) as usize))
    }

    fn whole(&self, entry: &Entry) -> Option<u64> {
        let len = if entry.kind == 3 { 2 } else { 4 };
        self.number(entry.bytes, 0, len.min(entry.bytes.len()))
    }

    /// The parts of a fraction. Type 10 can be negative.
    fn fraction(&self, entry: &Entry, index: usize) -> Option<(f64, f64)> {
        let part = |at| {
            let value = self.number(entry.bytes, at, 4)?;
            Some(match entry.kind {
                5 => value as f64,
                10 => f64::from(value as u32 as i32),
                _ => return None,
            })
        };
        let (a, b) = (part(index * 8)?, part(index * 8 + 4)?);
        (b != 0.0).then_some((a, b))
    }

    fn ratio(&self, entry: &Entry) -> Option<f64> {
        self.fraction(entry, 0).map(|(a, b)| a / b)
    }
}

/// "2013:07:18 13:12:03" with usual separators.
fn date(value: &str) -> String {
    let mut parts = value.splitn(2, ' ');
    let day = parts.next().unwrap_or_default().replace(':', "-");
    match parts.next() {
        // Cameras whose clock was never set write zeros.
        _ if day.starts_with("0000") || day.trim().is_empty() => String::new(),
        Some(time) => format!("{day} {time}"),
        None => day,
    }
}

/// `bytes` starts with the byte order: "II" or "MM".
pub fn parse(report: &mut Report, bytes: &[u8]) -> Option<()> {
    let bytes = bytes.strip_prefix(b"Exif\0\0").unwrap_or(bytes);
    let little = match bytes.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let r = Reader { bytes, little };
    if r.number(bytes, 2, 2)? != 42 {
        return None;
    }
    let (main, next) = r.table(r.number(bytes, 4, 4)? as usize)?;
    let general = report.general_mut();
    let (mut details, mut place) = (None, None);
    let (mut maker, mut model) = (String::new(), String::new());
    for entry in &main {
        let value = || text(entry.bytes);
        match entry.tag {
            0x010E => general.set_new("Description", value()),
            0x010F => maker = value(),
            0x0110 => model = value(),
            0x0131 => general.set_new("Encoded_Application", value()),
            0x0132 => general.set("Encoded_Date", date(&value())),
            0x013B => general.set_new("Performer", value()),
            0x8298 => general.set_new("Copyright", value()),
            0x8769 => details = r.whole(entry),
            0x8825 => place = r.whole(entry),
            0x0112 => {
                let angle = match r.whole(entry) {
                    Some(3 | 4) => "180°",
                    Some(5 | 6) => "90°",
                    Some(7 | 8) => "270°",
                    _ => "",
                };
                show(general, "Orientation", "Rotation", angle, angle);
            }
            _ => {}
        }
    }
    // Many models start with the name of their maker, often a shorter one.
    let first = model.split(' ').next().unwrap_or_default().to_owned();
    if !first.is_empty() && maker.to_lowercase().starts_with(&first.to_lowercase()) {
        model = model[first.len()..].trim().to_owned();
        maker = first;
    }
    general.set("Encoded_Hardware_CompanyName", &maker);
    general.set("Encoded_Hardware_Model", &model);
    general.set("Encoded_Hardware/String", format!("{maker} {model}").trim());
    if let Some((entries, _)) = details.and_then(|at| r.table(at as usize)) {
        for entry in &entries {
            let _ = detail(general, &r, entry);
        }
    }
    if let Some((entries, _)) = place.and_then(|at| r.table(at as usize)) {
        let _ = location(general, &r, &entries);
    }
    // The second table belongs to a small copy of the picture.
    if next > 0
        && let Some((entries, _)) = r.table(next)
    {
        let find = |tag| entries.iter().find(|e| e.tag == tag);
        let number = |tag| find(tag).and_then(|e| r.whole(e)).map(|n| n as usize);
        if let (Some(start), Some(len)) = (number(0x201), number(0x202)) {
            let mut s = Stream::new(Kind::Image);
            let picture = bytes.get(start..start.checked_add(len)?)?;
            image::probe(&mut s, picture)?;
            s.set("Type", "Thumbnail");
            s.set("MuxingMode", "Exif");
            s.set("StreamSize", len);
            report.push(s);
        }
    }
    Some(())
}

/// `name` is that of MediaInfo, `label` is for people.
fn show(general: &mut Stream, name: &str, label: &str, value: &str, shown: &str) {
    let shown = Some((label.to_owned(), shown.to_owned()));
    general.extra_as(name, value, shown);
}

fn detail(general: &mut Stream, r: &Reader, entry: &Entry) -> Option<()> {
    let mut add = |name: &str, label: &str, value: String, shown: String| {
        show(general, name, label, &value, &shown);
    };
    match entry.tag {
        0x829A => {
            let (a, b) = r.fraction(entry, 0)?;
            let seconds = a / b;
            let shown = match seconds {
                s if s > 0.0 && s < 0.4 => format!("1/{:.0} s", 1.0 / s),
                s => format!("{s} s"),
            };
            let value = format!("{seconds:.7}");
            add("ShutterSpeed_Time", "Exposure time", value, shown);
        }
        0x829D => {
            let value = format!("{:.1}", r.ratio(entry)?);
            let shown = format!("f/{value}");
            add("IrisFNumber", "Aperture", value, shown);
        }
        0x8822 => {
            let value = match r.whole(entry)? {
                1 => "Manual",
                2 => "Program AE",
                3 => "Aperture-priority AE",
                4 => "Shutter speed priority AE",
                5 => "Creative (Slow speed)",
                6 => "Action (High speed)",
                7 => "Portrait",
                8 => "Landscape",
                _ => return None,
            };
            let name = "AutoExposureMode";
            add(name, "Exposure program", value.into(), value.into());
        }
        0x8827 => {
            let value = r.whole(entry)?.to_string();
            add("ISOSensitivity", "ISO", value.clone(), value);
        }
        0x9003 => {
            let taken = date(&text(entry.bytes));
            general.set("Recorded_Date", taken);
        }
        0x9004 => general.set("Mastered_Date", date(&text(entry.bytes))),
        0x9204 => {
            let (a, b) = r.fraction(entry, 0)?;
            let digits = (b.abs().log10().ceil() as usize).min(3);
            let value = format!("{:.digits$}", a / b);
            let shown = match a {
                0.0 => "0 EV".to_owned(),
                a => format!("{:+.1} EV", a / b),
            };
            add("ExposureBiasValue", "Exposure compensation", value, shown);
        }
        0x9209 => {
            let fired = r.whole(entry)? & 1 == 1;
            let value = match (r.whole(entry)? >> 3 & 3, fired) {
                (1, true) => "On, Fired",
                (1, false) => "On, Did not fire",
                (2, true) => "Off, Fired",
                (2, false) => "Off, Did not fire",
                (3, true) => "Auto, Fired",
                (3, false) => "Auto, Did not fire",
                (_, true) => "Fired",
                _ => "No Flash",
            };
            add("Flash", "Flash", value.into(), value.into());
        }
        0x920A => {
            let (a, b) = r.fraction(entry, 0)?;
            let digits = if b > 1.0 { 3 } else { 0 };
            let value = format!("{:.digits$}", a / b);
            let shown = format!("{} mm", (a / b * 100.0).round() / 100.0);
            let name = "LensZoomActualFocalLength";
            add(name, "Focal length", value, shown);
        }
        0xA403 => {
            let auto = r.whole(entry)? == 0;
            let value = if auto { "Auto" } else { "Manual" };
            let name = "AutoWhiteBalanceMode";
            add(name, "White balance", value.into(), value.into());
        }
        0xA405 => {
            let value = r.whole(entry).filter(|n| *n > 0)?.to_string();
            let shown = format!("{value} mm");
            let name = "LensZoom35mmStillCameraEquivalent";
            add(name, "Focal length on 35 mm film", value, shown);
        }
        0xA434 => {
            let value = text(entry.bytes);
            add("LensModel", "Lens", value.clone(), value);
        }
        _ => {}
    }
    Some(())
}

fn location(general: &mut Stream, r: &Reader, entries: &[Entry]) -> Option<()> {
    let find = |tag| entries.iter().find(|e| e.tag == tag);
    let angle = |tag| {
        let entry = find(tag).filter(|e| e.count >= 3)?;
        let part = |index| r.fraction(entry, index).map(|(a, b)| a / b);
        Some((part(0)?, part(1)?, part(2).unwrap_or(0.0)))
    };
    let side = |tag| find(tag).map(|e| text(e.bytes));
    let written = |(degrees, minutes, seconds): (f64, f64, f64), side: String| {
        let all = degrees * 3600.0 + minutes * 60.0 + seconds;
        let (degrees, rest) = ((all / 3600.0).floor(), all % 3600.0);
        format!(
            "{degrees:.0}°{:02.0}'{:05.2}\"{side}",
            (rest / 60.0).floor(),
            rest % 60.0
        )
    };
    let latitude = written(angle(2)?, side(1)?);
    let longitude = written(angle(4)?, side(3)?);
    general.set("Recorded_Location", format!("{latitude} {longitude}"));
    Some(())
}
