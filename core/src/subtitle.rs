//! Subtitle files: SubRip, WebVTT, SSA/ASS, PGS and the index of VobSub.

use crate::bits::{be16, be32};
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use crate::tables;

/// Larger files are not subtitles.
const MAX_SIZE: u64 = 32 * 1024 * 1024;

pub fn text(source: &Source, report: &mut Report) -> Option<()> {
    let head = source.read(0, 4096);
    // Cheap test before a big file is read. UTF-16 has a zero in every second byte.
    let utf16 = head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]);
    if source.len() > MAX_SIZE || !utf16 && head.contains(&0) {
        return None;
    }
    let bytes = source.read(0, source.len());
    let content = if utf16 {
        let little = bytes[0] == 0xFF;
        let units = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| match little {
                true => u16::from_le_bytes(pair),
                false => u16::from_be_bytes(pair),
            });
        String::from_utf16_lossy(&units.collect::<Vec<_>>())
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let content = content.trim_start_matches('\u{feff}');

    let mut s = Stream::new(Kind::Text);
    let start = content.trim_start();
    if start.starts_with("# VobSub index file") {
        return vobsub(content, report);
    }
    if start.starts_with("[Script Info]") {
        let advanced = content.contains("[V4+ Styles]");
        s.set("Format", if advanced { "ASS" } else { "SSA" });
        events(&mut s, &script_events(content));
    } else if start.starts_with("WEBVTT") {
        s.set("Format", "WebVTT");
        events(&mut s, &cues(content));
    } else {
        // A number, then the times.
        let mut lines = start.lines();
        lines.next()?.trim().parse::<u32>().ok()?;
        times(lines.next()?)?;
        s.set("Format", "SubRip");
        events(&mut s, &cues(content));
    }
    s.set("Compression_Mode", "Lossless");
    s.set("StreamSize", source.len());
    let format = s.get("Format")?.to_owned();
    report.general_mut().set("Format", format);
    report.push(s);
    Some(())
}

/// The list that belongs to a .sub file: languages, and when each picture is shown.
fn vobsub(content: &str, report: &mut Report) -> Option<()> {
    report.general_mut().set("Format", "VobSub");
    let mut streams: Vec<(Stream, Vec<u64>)> = Vec::new();
    for line in content.lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        match name.trim() {
            "id" => {
                let mut s = Stream::new(Kind::Text);
                s.set("ID", streams.len());
                s.set("Format", "VobSub");
                let code = value.split(',').next().unwrap_or_default().trim();
                // "--" stands for an unknown language.
                if code != "--" {
                    s.set("Language", tables::language_code(code));
                }
                streams.push((s, Vec::new()));
            }
            "timestamp" => {
                let clock = value.split(',').next().unwrap_or_default();
                // The last colon stands in front of the milliseconds.
                let ms = clock.rsplit_once(':');
                let ms = ms.and_then(|(clock, ms)| time(&format!("{clock}.{ms}")));
                if let (Some(ms), Some((_, times))) = (ms, streams.last_mut()) {
                    times.push(ms);
                }
            }
            _ => {}
        }
    }
    for (mut s, times) in streams {
        s.set("Events_Total", times.len());
        if let (Some(first), Some(last)) = (times.first(), times.last()) {
            s.set("Duration", last.saturating_sub(*first));
            s.set("Duration_Start", first);
        }
        report.push(s);
    }
    Some(())
}

struct Event {
    start: u64,
    end: u64,
    lines: usize,
}

/// "00:01:02,500", "01:02.500" or "0:01:02.50" as milliseconds.
fn time(text: &str) -> Option<u64> {
    let (clock, fraction) = text.trim().split_once([',', '.'])?;
    let mut seconds = 0u64;
    for part in clock.split(':') {
        seconds = seconds.checked_mul(60)?.checked_add(part.parse().ok()?)?;
    }
    let digits = fraction.get(..fraction.len().min(3))?;
    let ms = digits.parse::<u64>().ok()? * 10u64.pow(3 - digits.len() as u32);
    seconds.checked_mul(1000)?.checked_add(ms)
}

fn times(line: &str) -> Option<(u64, u64)> {
    let (start, end) = line.split_once("-->")?;
    // Settings may follow the end time.
    Some((time(start)?, time(end.split_whitespace().next()?)?))
}

fn cues(content: &str) -> Vec<Event> {
    let mut events = Vec::new();
    let mut lines = content.lines();
    while let Some(line) = lines.next() {
        if let Some((start, end)) = times(line) {
            let lines = lines.by_ref().take_while(|l| !l.trim().is_empty()).count();
            events.push(Event { start, end, lines });
        }
    }
    events
}

fn script_events(content: &str) -> Vec<Event> {
    let dialogues = content.lines().filter_map(|l| l.strip_prefix("Dialogue:"));
    dialogues
        .filter_map(|line| {
            let mut parts = line.splitn(10, ',').skip(1);
            let (start, end) = (time(parts.next()?)?, time(parts.next()?)?);
            let text = parts.last()?;
            let lines = text.matches("\\N").count() + 1;
            Some(Event { start, end, lines })
        })
        .collect()
}

fn events(s: &mut Stream, events: &[Event]) {
    let start = events.iter().map(|e| e.start).min();
    let end = events.iter().map(|e| e.end).max();
    let (Some(start), Some(end)) = (start, end) else {
        return;
    };
    s.set("Duration", end.saturating_sub(start));
    s.set("Duration_Start", start);
    s.set("Duration_End", end);
    s.set("Events_Total", events.len());
    let shortest = events.iter().map(|e| e.end.saturating_sub(e.start)).min();
    s.set("Events_MinDuration", shortest.unwrap_or(0));
    s.set("Lines_Count", events.iter().map(|e| e.lines).sum::<usize>());
    let most = events.iter().map(|e| e.lines).max();
    s.set("Lines_MaxCountPerEvent", most.unwrap_or(0));
}

/// Blu-ray subtitles in a file of their own (.sup).
pub fn pgs(source: &Source, report: &mut Report) -> Option<()> {
    let mut s = Stream::new(Kind::Text);
    let (mut at, mut first, mut last, mut shown) = (0, None, 0, 0);
    while let Some(head) = source.exact(at, 13) {
        if head[..2] != *b"PG" || ![0x14, 0x15, 0x16, 0x17, 0x80].contains(&head[10]) {
            break;
        }
        last = u64::from(be32(&head, 2)?) / 90;
        first.get_or_insert(last);
        let size = be16(&head, 11)?;
        if head[10] == 0x16 {
            let body = source.read(at + 13, 11);
            if let (Some(width), Some(height)) = (be16(&body, 0), be16(&body, 2)) {
                s.set("Width", width);
                s.set("Height", height);
            }
            // Compositions without objects clear the screen.
            shown += usize::from(body.get(10).is_some_and(|n| *n > 0));
        }
        at += 13 + u64::from(size);
    }
    let first = first?;
    s.set("Format", "PGS");
    s.set("Duration", last.saturating_sub(first));
    s.set("Duration_Start", first);
    s.set("Duration_End", last);
    s.set("Events_Total", shown);
    s.set("StreamSize", at.min(source.len()));
    report.general_mut().set("Format", "PGS");
    report.push(s);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_kinds_of_times() {
        assert_eq!(time("00:01:02,500"), Some(62_500));
        assert_eq!(time("01:02.500"), Some(62_500));
        assert_eq!(time("0:01:02.50"), Some(62_500));
        assert_eq!(time("nonsense"), None);
        assert_eq!(times("00:01.000 --> 00:02.000 line:0"), Some((1000, 2000)));
    }

    #[test]
    fn blu_ray_subtitles() {
        let segment = |ms: u32, kind: u8, body: &[u8]| {
            let mut bytes = b"PG".to_vec();
            bytes.extend((ms * 90).to_be_bytes());
            bytes.extend([0, 0, 0, 0, kind, 0, body.len() as u8]);
            bytes.extend(body);
            bytes
        };
        let screen = |objects| [7, 128, 4, 56, 16, 0, 0, 0, 0, 0, objects];
        let parts = [
            segment(1000, 0x16, &screen(1)),
            segment(1000, 0x80, &[]),
            segment(3000, 0x16, &screen(0)),
            segment(3000, 0x80, &[]),
        ];
        let mut report = Report::new("a.sup".as_ref());
        pgs(&Source::memory(parts.concat()), &mut report).unwrap();
        let s = &report.streams[1];
        assert_eq!(s.get("Width"), Some("1920"));
        assert_eq!(s.get("Duration"), Some("2000"));
        assert_eq!(s.get("Events_Total"), Some("1"));
    }
}
