//! MPEG transport streams: .ts and .m2ts.

use super::raw;
use crate::bits::{Bits, be16, latin1};
use crate::codec::{self, Data, aac};
use crate::format::whole;
use crate::model::{Kind, Report, Stream};
use crate::source::Source;
use crate::tables;
use std::collections::BTreeMap;

/// Small files are read as a whole, of large ones only the start and the end.
const MAX_WHOLE: u64 = 128 * 1024 * 1024;
const HEAD: u64 = 48 * 1024 * 1024;
const TAIL: u64 = 8 * 1024 * 1024;
/// Data of one stream that is kept for the codec parsers.
const MAX_KEPT: usize = 4 * 1024 * 1024;

/// Size of a packet and where its sync byte is.
#[derive(Clone, Copy)]
pub struct Layout {
    size: usize,
    sync: usize,
}

pub fn recognise(head: &[u8]) -> Option<Layout> {
    let layouts = [(188, 0), (192, 4), (204, 0)];
    let layouts = layouts.map(|(size, sync)| Layout { size, sync });
    layouts.into_iter().find(|l| {
        let mut marks = head.iter().skip(l.sync).step_by(l.size).take(8);
        let count = marks.len();
        // A short file must consist of whole packets.
        count >= 3 && marks.all(|&b| b == 0x47)
    })
}

#[derive(Default)]
struct Program {
    number: u16,
    pmt: u16,
    pcr: u16,
    name: String,
    provider: String,
    service: u8,
}

#[derive(Default)]
struct Elementary {
    program: usize,
    order: usize,
    kind: u8,
    language: String,
    registration: String,
    format: &'static str,
    bytes: u64,
    data: Data,
    kept: usize,
    /// The packet being read, and its time stamp.
    current: Vec<u8>,
    current_time: Option<u64>,
    started: bool,
    first: Option<u64>,
    last: Option<u64>,
    /// The packet with the last time stamp.
    last_packet: Vec<u8>,
    packets: u64,
}

#[derive(Default)]
struct State {
    programs: Vec<Program>,
    streams: BTreeMap<u16, Elementary>,
    sections: BTreeMap<u16, Vec<u8>>,
    /// First and last clock with the place in the file.
    clock: Option<[(u64, u64); 2]>,
    /// Only the time stamps matter at the end of a large file.
    tail: bool,
}

pub fn parse(source: &Source, report: &mut Report, layout: Layout) -> Option<()> {
    let len = source.len();
    let mut state = State::default();
    let complete = len <= MAX_WHOLE;
    let size = layout.size as u64;
    if complete {
        read(source, layout, 0, len, &mut state);
    } else {
        read(source, layout, 0, HEAD, &mut state);
        for stream in state.streams.values_mut() {
            finish_packet(stream, false);
            stream.started = false;
        }
        state.tail = true;
        read(source, layout, (len - TAIL) / size * size, len, &mut state);
    }
    for stream in state.streams.values_mut() {
        finish_packet(stream, state.tail);
    }

    let general = report.general_mut();
    let blu_ray = layout.size == 192;
    general.set("Format", if blu_ray { "BDAV" } else { "MPEG-TS" });
    let mut variable = false;
    if let Some([(from, start), (to, end)]) = state.clock
        && to > from
        && end > start
    {
        // The clock runs at 27 MHz. The packets after its last value count as well.
        let ms = (to - from) as f64 / 27_000.0 * len as f64 / (end - start) as f64;
        general.set("Duration", format!("{ms:.6}"));
        variable = true;
    }
    for program in state.programs.iter().take(1) {
        set_id(general, program.number.into());
    }

    let mut made: Vec<(usize, u16, Stream)> = Vec::new();
    for (&pid, stream) in &state.streams {
        if let Some(s) = make_stream(pid, stream, &state.programs, complete) {
            made.push((stream.program, pid, s));
        }
    }
    made.sort_by_key(|(program, pid, _)| (*program, state.streams[pid].order));
    let video_delay = made
        .iter()
        .find(|m| m.2.kind == Kind::Video)
        .and_then(|m| m.2.number("Delay"));
    for (_, _, s) in &mut made {
        if let (Kind::Audio, Some(video), Some(own)) = (s.kind, video_delay, s.number("Delay")) {
            s.set("Video_Delay", whole(own - video));
        }
    }
    let menus = state
        .programs
        .iter()
        .enumerate()
        .filter_map(|(index, program)| make_menu(index, program, &made))
        .collect::<Vec<_>>();
    if variable && made.iter().any(|m| m.2.is("BitRate_Mode", "VBR")) {
        report.general_mut().set("OverallBitRate_Mode", "VBR");
    }
    for (.., s) in made {
        report.push(s);
    }
    for menu in menus {
        report.push(menu);
    }
    Some(())
}

pub(super) fn hex_id(id: u32) -> String {
    format!("{id} (0x{id:X})")
}

fn set_id(s: &mut Stream, id: u32) {
    s.set("ID", id);
    s.set("ID/String", hex_id(id));
}

fn read(source: &Source, layout: Layout, start: u64, end: u64, state: &mut State) {
    let step = layout.size * 20_000;
    let mut at = start;
    while at < end {
        let bytes = source.read(at, step as u64);
        if bytes.is_empty() {
            return;
        }
        for (index, packet) in bytes.chunks_exact(layout.size).enumerate() {
            let place = at + (index * layout.size) as u64;
            let packet = &packet[layout.sync..layout.sync + 188];
            // Lost packets are skipped; the parsers cope with gaps.
            if packet[0] == 0x47 {
                let _ = read_packet(packet, place, state);
            }
        }
        at += step as u64;
    }
}

fn read_packet(packet: &[u8], place: u64, state: &mut State) -> Option<()> {
    let pid = be16(packet, 1)? & 0x1FFF;
    let starts = packet[1] & 0x40 != 0;
    let control = packet[3] >> 4 & 3;
    let mut at = 4;
    if control & 2 != 0 {
        let len = usize::from(packet[4]);
        if len >= 7 && packet[5] & 0x10 != 0 {
            let mut b = Bits::new(&packet[6..12]);
            let base = b.u64(33)?;
            b.skip(6)?;
            let clock = base * 300 + b.u64(9)?;
            let wanted = state
                .programs
                .first()
                .is_none_or(|p| p.pcr == pid || p.pcr == 0);
            if wanted {
                let now = (clock, place);
                let clocks = state.clock.get_or_insert([now, now]);
                clocks[1] = now;
            }
        }
        at += 1 + len;
    }
    if control & 1 == 0 {
        return None;
    }
    let payload = packet.get(at..)?;
    if let Some(stream) = state.streams.get_mut(&pid) {
        add_payload(stream, payload, starts, state.tail);
        return Some(());
    }
    let table = pid == 0 || pid == 0x11 || state.programs.iter().any(|p| p.pmt == pid);
    if !table || state.tail {
        return None;
    }
    // Tables can take several packets.
    let section = state.sections.entry(pid).or_default();
    if starts {
        section.clear();
        section.extend(payload.get(1 + usize::from(*payload.first()?)..)?);
    } else if !section.is_empty() {
        section.extend(payload);
    }
    let len = usize::from(be16(section, 1)? & 0xFFF) + 3;
    if section.len() < len || len < 12 {
        return None;
    }
    let section = state.sections.remove(&pid)?;
    let body = &section[..len - 4];
    match (pid, body[0]) {
        (0, 0) => programs(state, body),
        (0x11, 0x42) => services(state, body)?,
        (_, 2) => streams(state, pid, body)?,
        _ => {}
    }
    Some(())
}

fn programs(state: &mut State, body: &[u8]) {
    for entry in body[8..].as_chunks::<4>().0 {
        let (number, pmt) = (
            u16::from_be_bytes([entry[0], entry[1]]),
            u16::from_be_bytes([entry[2], entry[3]]) & 0x1FFF,
        );
        if number != 0 && !state.programs.iter().any(|p| p.number == number) {
            state.programs.push(Program {
                number,
                pmt,
                ..Program::default()
            });
        }
    }
}

/// Descriptors: tag and content.
fn descriptors(mut bytes: &[u8]) -> Vec<(u8, &[u8])> {
    let mut found = Vec::new();
    while let [tag, len, rest @ ..] = bytes {
        let len = usize::from(*len).min(rest.len());
        found.push((*tag, &rest[..len]));
        bytes = &rest[len..];
    }
    found
}

fn dvb_text(bytes: &[u8]) -> String {
    match bytes {
        // The first byte can choose an alphabet; 0x15 is UTF-8.
        [0x15, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0x01..=0x0F, rest @ ..] => latin1(rest),
        [0x10, _, _, rest @ ..] => latin1(rest),
        _ => crate::bits::text(bytes),
    }
}

fn services(state: &mut State, body: &[u8]) -> Option<()> {
    let mut at = 11;
    while let Some(number) = be16(body, at) {
        let len = usize::from(be16(body, at + 3)? & 0xFFF);
        let list = body.get(at + 5..at + 5 + len)?;
        at += 5 + len;
        let Some(program) = state.programs.iter_mut().find(|p| p.number == number) else {
            continue;
        };
        for (_, service) in descriptors(list).iter().filter(|d| d.0 == 0x48) {
            program.service = *service.first()?;
            let split = 2 + usize::from(*service.get(1)?);
            program.provider = dvb_text(service.get(2..split)?);
            program.name = dvb_text(service.get(split + 1..)?);
        }
    }
    Some(())
}

fn streams(state: &mut State, pid: u16, body: &[u8]) -> Option<()> {
    let number = be16(body, 3)?;
    let program = state
        .programs
        .iter()
        .position(|p| p.pmt == pid && p.number == number)?;
    state.programs[program].pcr = be16(body, 8)? & 0x1FFF;
    let info = usize::from(be16(body, 10)? & 0xFFF);
    let own = descriptors(body.get(12..12 + info)?);
    let blu_ray = own.iter().any(|d| d.0 == 5 && d.1.starts_with(b"HDMV"));
    let mut at = 12 + info;
    let mut order = 0;
    while let (Some(&kind), Some(pid), Some(len)) =
        (body.get(at), be16(body, at + 1), be16(body, at + 3))
    {
        let len = usize::from(len & 0xFFF);
        let list = descriptors(body.get(at + 5..at + 5 + len)?);
        at += 5 + len;
        let pid = pid & 0x1FFF;
        let mut stream = Elementary {
            program,
            order,
            kind,
            ..Elementary::default()
        };
        order += 1;
        stream.format = match kind {
            1 | 2 => "MPEG Video",
            3 | 4 => "MPEG Audio",
            0x0F | 0x11 => "AAC",
            0x10 => "MPEG-4 Visual",
            0x1B | 0x20 => "AVC",
            0x24 => "HEVC",
            0x33 => "VVC",
            0x80 if blu_ray => "PCM",
            0x80 => "MPEG Video",
            0x81 => "AC-3",
            0x82 | 0x85 | 0x86 => "DTS",
            0x83 => "TrueHD",
            0x84 | 0x87 => "E-AC-3",
            0x90 => "PGS",
            0xEA => "VC-1",
            _ => "",
        };
        for (tag, content) in list {
            match tag {
                0x05 => stream.registration = latin1(content.get(..4).unwrap_or_default()),
                0x0A => {
                    let code = latin1(content.get(..3).unwrap_or_default());
                    stream.language = tables::language_code(&code);
                }
                0x6A => stream.format = "AC-3",
                0x7A => stream.format = "E-AC-3",
                0x7B => stream.format = "DTS",
                0x7C => stream.format = "AAC",
                0x56 => stream.format = "Teletext",
                0x59 => stream.format = "DVB Subtitle",
                _ => {}
            }
            if [0x56, 0x59].contains(&tag) {
                let code = latin1(content.get(..3).unwrap_or_default());
                stream.language = tables::language_code(&code);
            }
        }
        if stream.format.is_empty() {
            stream.format = match stream.registration.as_str() {
                "AC-3" => "AC-3",
                "EAC3" => "E-AC-3",
                "DTS1" | "DTS2" | "DTS3" => "DTS",
                "HEVC" => "HEVC",
                "Opus" => "Opus",
                "AV01" => "AV1",
                "VC-1" => "VC-1",
                _ => "",
            };
        }
        state.streams.entry(pid).or_insert(stream);
    }
    Some(())
}

fn add_payload(stream: &mut Elementary, payload: &[u8], starts: bool, tail: bool) {
    if starts {
        finish_packet(stream, tail);
        stream.started = false;
        let Some((time, body)) = packet_head(payload) else {
            return;
        };
        stream.started = true;
        stream.current_time = time;
        add_bytes(stream, body);
    } else if stream.started {
        add_bytes(stream, payload);
    }
}

fn add_bytes(stream: &mut Elementary, body: &[u8]) {
    stream.bytes += body.len() as u64;
    if stream.current.len() < MAX_KEPT {
        stream.current.extend(body);
    }
}

/// Time stamp and content of a PES packet.
fn packet_head(payload: &[u8]) -> Option<(Option<u64>, &[u8])> {
    if payload.get(..3)? != [0, 0, 1] {
        return None;
    }
    let body = payload.get(9 + usize::from(*payload.get(8)?)..)?;
    let time = if payload[7] & 0x80 != 0 {
        let mut b = Bits::new(payload.get(9..14)?);
        b.skip(4)?;
        let high = b.u64(3)?;
        b.skip(1)?;
        let middle = b.u64(15)?;
        b.skip(1)?;
        Some(high << 30 | middle << 15 | b.u64(15)?)
    } else {
        None
    };
    Some((time, body))
}

fn finish_packet(stream: &mut Elementary, tail: bool) {
    let packet = std::mem::take(&mut stream.current);
    if packet.is_empty() {
        return;
    }
    stream.packets += 1;
    if let Some(time) = stream.current_time.take() {
        let first = *stream.first.get_or_insert(time);
        // Frames are not stored in the order of their display.
        if time < first && !tail && first - time < 90_000 * 10 {
            stream.first = Some(time);
        }
        if stream.last.is_none_or(|last| time >= last) {
            stream.last = Some(time);
            stream.last_packet.clone_from(&packet);
        }
    }
    if !tail && stream.kept < MAX_KEPT && stream.data.frames.len() < 60 {
        stream.kept += packet.len();
        stream.data.frames.push(packet);
    }
}

fn make_stream(
    pid: u16,
    stream: &Elementary,
    programs: &[Program],
    complete: bool,
) -> Option<Stream> {
    let kind = match stream.format {
        "MPEG Video" | "MPEG-4 Visual" | "AVC" | "HEVC" | "VVC" | "VC-1" | "AV1" => Kind::Video,
        "PGS" | "Teletext" | "DVB Subtitle" => Kind::Text,
        "" => return None,
        _ => Kind::Audio,
    };
    let mut s = Stream::new(kind);
    s.set(
        "StreamOrder",
        format!("{}-{}", stream.program, stream.order),
    );
    set_id(&mut s, pid.into());
    let program = programs.get(stream.program)?;
    s.set("MenuID", program.number);
    s.set("MenuID/String", hex_id(program.number.into()));
    s.set("Format", stream.format);
    s.set("CodecID", stream.kind);
    s.set("Language", &stream.language);
    codec::probe(&mut s, &stream.data);
    if stream.format == "AAC" && s.has("SamplingRate") {
        let object = stream.data.frames.first().and_then(|f| aac::adts(f));
        let object = object.map_or(2, |h| h.object);
        s.set("CodecID", format!("{}-{object}", stream.kind));
        s.set(
            "MuxingMode",
            if stream.kind == 0x11 { "LATM" } else { "ADTS" },
        );
        s.set("BitRate_Mode", "VBR");
    }
    s.extra_as("format_identifier", &stream.registration, None);
    if let (Some(first), Some(last)) = (stream.first, stream.last) {
        // The counter starts again after 26 hours.
        let span = last.wrapping_sub(first) & ((1 << 33) - 1);
        let mut ms = span as f64 / 90.0;
        match kind {
            Kind::Video => {
                let rate = s.number("FrameRate_Num").zip(s.number("FrameRate_Den"));
                let count = stream.packets as f64;
                match rate {
                    Some((num, den)) => ms += den * 1000.0 / num,
                    None if complete && count > 1.0 && ms > 0.0 => {
                        ms += ms / (count - 1.0);
                        set_measured_rate(&mut s, count * 1000.0 / ms);
                    }
                    None => {}
                }
            }
            Kind::Audio => ms += raw::sum(stream.format, &stream.last_packet).ms(),
            _ => {}
        }
        if ms > 0.0 {
            let rates = s.number("SamplingRate").zip(s.number("SamplesPerFrame"));
            if let Some((rate, samples)) = rates.filter(|_| complete) {
                s.set("FrameCount", whole(ms * rate / samples / 1000.0));
            }
            s.set("Duration", whole(ms));
        }
        s.set("Delay", format!("{:.6}", first as f64 / 90.0));
        s.set("Delay_Source", "Container");
    }
    if complete && !s.has("BitRate") {
        s.set("StreamSize", stream.bytes);
    }
    Some(s)
}

/// Rates measured from time stamps are close to a usual one, or stay as they are.
pub(super) fn set_measured_rate(s: &mut Stream, rate: f64) {
    let usual = [
        (24_000, 1001),
        (24, 1),
        (25, 1),
        (30_000, 1001),
        (30, 1),
        (50, 1),
        (60_000, 1001),
        (60, 1),
    ];
    let near = |(num, den): &(u32, u32)| {
        let usual = f64::from(*num) / f64::from(*den);
        (usual - rate).abs() / usual < 0.0004
    };
    match usual.iter().find(|r| near(r)) {
        Some((num, den)) => codec::avc::set_rate(s, (*num).into(), (*den).into()),
        None => s.set("FrameRate", format!("{rate:.3}")),
    }
}

fn make_menu(index: usize, program: &Program, made: &[(usize, u16, Stream)]) -> Option<Stream> {
    let own: Vec<&(usize, u16, Stream)> = made.iter().filter(|m| m.0 == index).collect();
    if own.is_empty() {
        return None;
    }
    let mut menu = Stream::new(Kind::Menu);
    menu.set("StreamOrder", index);
    set_id(&mut menu, program.pmt.into());
    menu.set("MenuID", program.number);
    menu.set("MenuID/String", hex_id(program.number.into()));
    let list = |value: &dyn Fn(&Stream) -> String| {
        let values: Vec<String> = own.iter().map(|m| value(&m.2)).collect();
        values.join(" / ")
    };
    let format = |s: &Stream| s.get("Format").unwrap_or_default().to_owned();
    menu.set("Format", list(&format));
    menu.set("List_StreamKind", list(&|s| (s.kind as usize).to_string()));
    let position = |s: &Stream| {
        let same = made.iter().filter(|m| m.2.kind == s.kind);
        let ids = same.map(|m| m.2.get("ID")).collect::<Vec<_>>();
        let found = ids.iter().position(|id| *id == s.get("ID"));
        found.unwrap_or(0).to_string()
    };
    menu.set("List_StreamPos", list(&position));
    let named = |s: &Stream| {
        let language = s.get("Language").map(tables::language_name);
        let language = language.map(|l| format!(", {l}")).unwrap_or_default();
        let id = s.get("ID/String").unwrap_or_default();
        format!("{id} ({}{language})", format(s))
    };
    menu.set("List/String", list(&named));
    if own.iter().any(|m| m.2.has("Language")) {
        let language = |s: &Stream| s.get("Language").unwrap_or_default().to_owned();
        menu.set("Language", list(&language));
    }
    menu.set("ServiceName", &program.name);
    menu.set("ServiceProvider", &program.provider);
    let service = match program.service {
        0x01 => "digital television",
        0x02 => "digital radio sound",
        0x03 => "Teletext",
        0x0C => "data broadcast",
        0x11 => "MPEG-2 HD digital television",
        0x16 => "advanced codec SD digital television",
        0x19 => "advanced codec HD digital television",
        0x1F => "HEVC digital television",
        _ => "",
    };
    menu.set("ServiceType", service);
    Some(menu)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_sizes_are_recognised() {
        let packets = |size: usize, sync: usize| {
            let mut bytes = vec![0; size * 10];
            bytes
                .iter_mut()
                .skip(sync)
                .step_by(size)
                .for_each(|b| *b = 0x47);
            bytes
        };
        assert_eq!(recognise(&packets(188, 0)).map(|l| l.size), Some(188));
        assert_eq!(recognise(&packets(192, 4)).map(|l| l.size), Some(192));
        assert!(recognise(&packets(100, 0)).is_none());
    }

    #[test]
    fn time_stamps_of_packets() {
        let packet = [
            0, 0, 1, 0xE0, 0, 0, 0x80, 0x80, 5, 0x21, 0, 5, 0xBF, 0x21, 9,
        ];
        let (time, body) = packet_head(&packet).unwrap();
        assert_eq!(time, Some(90_000));
        assert_eq!(body, [9]);
    }
}
