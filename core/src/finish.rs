//! What follows from the values found: bit rates, sizes, and texts for people.
//! The estimates are those of MediaInfoLib (`Streams_Finish_InterStreams`).

use crate::format;
use crate::model::{Kind, Report, Stream};
use crate::tables;

pub fn finish(report: &mut Report) {
    for stream in &mut report.streams[1..] {
        match stream.kind {
            Kind::Video => video(stream),
            Kind::Audio => audio(stream),
            _ => {}
        }
        rates(stream);
    }
    general(report);
    for stream in &mut report.streams[1..] {
        if stream.kind == Kind::Video {
            density(stream);
        }
    }
    let size = report.general().number("FileSize").unwrap_or(0.0);
    for stream in &mut report.streams {
        summaries(stream);
        strings(stream, size);
    }
}

fn video(s: &mut Stream) {
    if let (Some(num), Some(den)) = (s.number("FrameRate_Num"), s.number("FrameRate_Den"))
        && den > 0.0
    {
        s.set_new("FrameRate", format!("{:.3}", num / den));
    }
    let rate = exact_rate(s);
    if let Some(rate) = rate {
        let variable = s.is("FrameRate_Mode", "VFR");
        match (s.number("Duration"), s.number("FrameCount")) {
            (Some(ms), None) if !variable => {
                s.set("FrameCount", format!("{:.0}", ms * rate / 1000.0));
            }
            (None, Some(count)) => s.set("Duration", format!("{:.0}", count * 1000.0 / rate)),
            _ => {}
        }
    }
    if let (Some(width), Some(height)) = (s.number("Width"), s.number("Height"))
        && height > 0.0
    {
        s.set_new("PixelAspectRatio", "1.000");
        let pixel = s.number("PixelAspectRatio").unwrap_or(1.0);
        let ratio = format!("{:.3}", width * pixel / height);
        s.set_new("DisplayAspectRatio", ratio);
    }
}

/// The frame rate, from the fraction if there is one.
fn exact_rate(s: &Stream) -> Option<f64> {
    let fraction = || Some(s.number("FrameRate_Num")? / s.number("FrameRate_Den")?);
    let rate = fraction().or_else(|| s.number("FrameRate"))?;
    (rate > 0.0 && rate.is_finite()).then_some(rate)
}

fn audio(s: &mut Stream) {
    let Some(rate) = s.number("SamplingRate").filter(|r| *r > 0.0) else {
        return;
    };
    if let Some(ms) = s.number("Duration") {
        s.set_new("SamplingCount", format!("{:.0}", ms * rate / 1000.0));
    }
    if let Some(samples) = s.number("SamplesPerFrame").filter(|n| *n > 0.0) {
        s.set_new("FrameRate", format!("{:.3}", rate / samples));
    }
}

/// Each of bit rate, duration and size follows from the other two.
fn rates(s: &mut Stream) {
    if s.kind == Kind::Menu || s.kind == Kind::Image {
        return;
    }
    let ms = duration(s);
    let (rate, size) = (s.number("BitRate"), s.number("StreamSize"));
    match (rate, ms, size) {
        (None, Some(ms), Some(size)) if ms > 0.0 && size > 0.0 => {
            s.set("BitRate", format!("{:.0}", size * 8000.0 / ms));
        }
        (Some(rate), None, Some(size)) if rate > 0.0 && size > 0.0 => {
            s.set("Duration", format!("{:.0}", size * 8000.0 / rate));
        }
        (Some(rate), Some(ms), None) if rate > 0.0 && ms > 0.0 => {
            s.set("StreamSize", format!("{:.0}", rate * ms / 8000.0));
        }
        _ => {}
    }
    if s.has("BitRate") && s.get("BitRate") == s.get("BitRate_Maximum") {
        s.remove("BitRate_Maximum");
        s.set_new("BitRate_Mode", "CBR");
    }
}

/// Milliseconds. For video from the frames, which is more precise.
fn duration(s: &Stream) -> Option<f64> {
    if s.kind == Kind::Video
        && let (Some(count), Some(rate)) = (s.number("FrameCount"), exact_rate(s))
        && count > 0.0
    {
        return Some(count * 1000.0 / rate);
    }
    s.number("Duration")
}

fn general(report: &mut Report) {
    let mut general = std::mem::replace(report.general_mut(), Stream::new(Kind::General));
    let streams = &report.streams[1..];
    let media = || {
        let without = [Kind::Menu, Kind::Image];
        streams.iter().filter(move |s| !without.contains(&s.kind))
    };
    let file_size = general.number("FileSize").unwrap_or(0.0);

    if !general.has("Duration") {
        let longest = media()
            .filter_map(|s| s.number("Duration"))
            .fold(0.0, f64::max);
        if longest >= 1.0 {
            general.set("Duration", format!("{longest:.0}"));
        }
    }
    if let Some(ms) = general.number("Duration").filter(|ms| *ms > 0.0) {
        let mut ms = ms;
        if let Some(video) = streams.iter().find(|s| s.kind == Kind::Video)
            && general.get("Duration") == video.get("Duration")
        {
            ms = duration(video).unwrap_or(ms);
        }
        general.set_new("OverallBitRate", format!("{:.0}", file_size * 8000.0 / ms));
    }
    estimate_video(report, &general, file_size);

    let streams = &report.streams[1..];
    let sizes = streams.iter().filter(|s| s.kind != Kind::Menu).map(|s| {
        let size = s.number("Source_StreamSize").or(s.number("StreamSize"));
        // Subtitles are too small to matter when their size is unknown.
        size.or((s.kind == Kind::Text).then_some(0.0))
    });
    if let Some(total) = sizes.sum::<Option<f64>>()
        && total > 0.0
        && (total == file_size || total + 4.0 <= file_size)
    {
        general.set_new("StreamSize", format!("{:.0}", file_size - total));
    }

    let timed = |s: &&Stream| matches!(s.kind, Kind::Video | Kind::Audio | Kind::Text);
    let mode = |s: &Stream, mode| s.is("BitRate_Mode", mode);
    if streams.iter().filter(timed).any(|s| mode(s, "VBR")) {
        general.set_new("OverallBitRate_Mode", "VBR");
    } else if streams.iter().filter(timed).count() > 0
        && streams.iter().filter(timed).all(|s| mode(s, "CBR"))
    {
        general.set_new("OverallBitRate_Mode", "CBR");
    }

    if let Some(video) = streams.iter().find(|s| s.kind == Kind::Video) {
        general.set_new("FrameRate", video.get("FrameRate").unwrap_or_default());
        general.set_new("FrameCount", video.get("FrameCount").unwrap_or_default());
    }
    for (field, kind) in [
        ("VideoCount", Kind::Video),
        ("AudioCount", Kind::Audio),
        ("TextCount", Kind::Text),
        ("ImageCount", Kind::Image),
        ("MenuCount", Kind::Menu),
    ] {
        let count = report.count(kind);
        if count > 0 {
            general.set(field, count);
        }
    }
    *report.general_mut() = general;
}

/// The bit rate of the only video stream is what the others leave over.
fn estimate_video(report: &mut Report, general: &Stream, file_size: f64) {
    if report.count(Kind::Video) != 1 {
        return;
    }
    let Some(overall) = general.number("OverallBitRate").filter(|r| *r >= 1e4) else {
        return;
    };
    // Share of the container, and bits per second lost for each stream.
    let format = general.get("Format").unwrap_or_default();
    let (whole, video, others, minus) = match format {
        "MPEG-TS" | "BDAV" => (0.98, 0.97, 0.96, 0.0),
        "Matroska" => (0.99, 0.99, 0.99, 0.0),
        "MPEG-4" => (1.0, 1.0, 1.0, 0.0),
        _ => (0.98, 0.98, 0.98, 2000.0),
    };
    let mut left = overall * whole - minus * 2.5;
    for stream in &report.streams {
        match (stream.kind, stream.number("BitRate")) {
            (Kind::Audio, None) => return,
            (Kind::Audio, Some(rate)) => left -= rate / others + minus,
            (Kind::Text, rate) => left -= rate.unwrap_or(0.0) / others + minus,
            _ => {}
        }
    }
    let Some(stream) = report.streams.iter_mut().find(|s| s.kind == Kind::Video) else {
        return;
    };
    if left < 1e4 || stream.has("BitRate") || stream.has("StreamSize") {
        return;
    }
    let rate = left * video - minus;
    stream.set("BitRate", format!("{rate:.0}"));
    if let Some(ms) = duration(stream) {
        let size = (rate * ms / 8000.0).min(file_size);
        stream.set("StreamSize", format!("{size:.0}"));
    }
}

fn density(s: &mut Stream) {
    let value = || {
        let pixels = s.number("Width")? * s.number("Height")?;
        Some(s.number("BitRate")? / (pixels * exact_rate(s)?))
    };
    if let Some(value) = value().filter(|v| v.is_finite()) {
        s.set("Bits-(Pixel*Frame)", format!("{value:.3}"));
    }
}

fn join(parts: &[Option<String>]) -> String {
    let parts: Vec<&str> = parts.iter().flatten().map(String::as_str).collect();
    parts.join(" / ")
}

/// Texts made of several fields.
fn summaries(s: &mut Stream) {
    let own = |s: &Stream, name: &str| s.get(name).map(str::to_owned);
    if let Some(format) = own(s, "Format") {
        let extra = own(s, "Format_AdditionalFeatures");
        let name = match &extra {
            // The channels beyond 5.1 are always E-AC-3.
            Some(extra) if extra.starts_with("Dep") => format!("E-AC-3{}", &extra[3..]),
            Some(extra) => format!("{format} {extra}"),
            None => format.clone(),
        };
        s.set("Format/String", name);
        let info = match (tables::format_info(&format), extra.as_deref()) {
            (info, Some("LC")) => format!("{info} Low Complexity"),
            (info, Some("LC SBR")) => {
                format!("{info} Low Complexity with Spectral Band Replication")
            }
            (info, Some("LC SBR PS")) => format!(
                "{info} Low Complexity with Spectral Band Replication and Parametric Stereo"
            ),
            (_, Some("JOC" | "Dep JOC")) => "Enhanced AC-3 with Joint Object Coding".to_owned(),
            (_, Some("Dep")) => "Enhanced AC-3".to_owned(),
            (info, Some("16-ch")) => format!("{info} with 16-channel presentation"),
            (info, _) => info.to_owned(),
        };
        s.set_new("Format/Info", info);
    }
    let settings = match s.kind {
        Kind::Video => join(&[
            s.is("Format_Settings_CABAC", "Yes")
                .then(|| "CABAC".to_owned()),
            own(s, "Format_Settings_RefFrames").map(|n| format!("{n} Ref Frames")),
        ]),
        Kind::Audio if s.is("Format", "PCM") => join(&[
            own(s, "Format_Settings_Endianness"),
            own(s, "Format_Settings_Sign"),
        ]),
        Kind::Audio if !s.is("Format", "DTS") => join(&[
            own(s, "Format_Settings_Mode"),
            own(s, "Format_Settings_ModeExtension"),
        ]),
        _ => String::new(),
    };
    if s.kind != Kind::General && s.kind != Kind::Menu {
        s.set_new("Format_Settings", settings);
    }
    if let (Some(name), Some(version)) = (
        own(s, "Encoded_Library_Name").filter(|_| s.kind == Kind::Video),
        own(s, "Encoded_Library_Version"),
    ) {
        s.set("Encoded_Library/String", format!("{name} {version}"));
    }
    if s.kind == Kind::Video && s.has("HDR_Format") {
        let compatible = own(s, "HDR_Format_Compatibility");
        let profile = own(s, "HDR_Format_Profile").map(|profile| {
            let level = own(s, "HDR_Format_Level").unwrap_or_default();
            format!("{profile}.{level}")
        });
        let parts = [
            own(s, "HDR_Format"),
            own(s, "HDR_Format_Version").map(|v| format!("Version {v}")),
            profile,
            own(s, "HDR_Format_Settings"),
            compatible.map(|c| format!("{c} compatible")),
        ];
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        s.set("HDR_Format/String", parts.join(", "));
    }
}

/// The word for a short code.
fn word(value: &str) -> &str {
    match value {
        "CBR" | "CFR" => "Constant",
        "VBR" | "VFR" => "Variable",
        "TFF" => "Top Field First",
        "BFF" => "Bottom Field First",
        "CM" => "Complete Main",
        "ME" => "Music and Effects",
        "VI" => "Visually Impaired",
        "HI" => "Hearing Impaired",
        "Aligned" => "Aligned on interleaves",
        "Split" => "Split across interleaves",
        other => other,
    }
}

/// Fills the "/String" fields.
fn strings(s: &mut Stream, file_size: f64) {
    let rate = exact_rate(s).filter(|_| matches!(s.kind, Kind::General | Kind::Video));
    let mut made: Vec<(&'static str, String)> = Vec::new();
    let mut add = |kind: Kind, name: &str, suffix: &str, value: String| {
        if let Some(field) = tables::field(kind, &format!("{name}/String{suffix}")) {
            made.push((field.name, value));
        }
    };
    for (field, value) in s.fields() {
        let (kind, name) = (s.kind, field.name);
        let number = value.parse::<f64>().ok();
        let text = match (name, field.unit, number) {
            (n, ..) if n.contains('/') => continue,
            (
                "Format"
                | "HDR_Format"
                | "Format_Settings_SBR"
                | "Format_Settings_PS"
                | "FrameRate_Num"
                | "FrameRate_Den",
                ..,
            ) => continue,
            ("CodecID" | "UniqueID", ..) if kind != Kind::General => continue,
            ("CodecID", ..) => match (s.get("CodecID_Version"), s.get("CodecID_Compatible")) {
                (Some(version), Some(all)) => format!("{value} {version} ({all})"),
                (None, Some(all)) => format!("{value} ({all})"),
                _ => value.to_owned(),
            },
            ("Language", ..) => {
                let names = value.split(" / ").map(tables::language_name);
                names.collect::<Vec<_>>().join(" / ")
            }
            ("DisplayAspectRatio", _, Some(ratio)) => format::aspect_ratio(ratio),
            ("Rotation" | "Video_Delay", _, Some(0.0)) => continue,
            ("Rotation", _, Some(angle)) => format!("{angle:.0}°"),
            ("Format_Settings_GMC", _, Some(0.0)) => "No warppoints".to_owned(),
            ("Interleave_Duration", ..) => {
                let frames = s.get("Interleave_VideoFrames").unwrap_or_default();
                format!("{value} ms ({frames} video frame)")
            }
            (_, "ms", Some(ms)) => {
                add(kind, name, "1", format::duration_long(ms));
                add(kind, name, "2", format::duration(ms));
                let clock = format::clock(ms);
                if let Some(rate) = rate {
                    let frames = format::clock_frames(ms, rate);
                    add(kind, name, "5", format!("{clock} ({frames})"));
                    add(kind, name, "4", frames);
                }
                add(kind, name, "3", clock);
                format::duration(ms)
            }
            (_, "byte", Some(bytes)) => {
                for digits in 1..=4 {
                    let size = format::size(bytes, digits);
                    add(kind, name, &digits.to_string(), size);
                }
                let text = format::size(bytes, 3);
                if name == "FileSize" || file_size <= 0.0 || bytes > file_size {
                    text
                } else {
                    let share = format!("{text} ({:.0}%)", bytes * 100.0 / file_size);
                    add(kind, name, "5", share.clone());
                    share
                }
            }
            (_, "bps" | "Hz", Some(n)) => format::kilo(n, field.unit),
            ("FrameRate", _, Some(_)) => match (s.get("FrameRate_Num"), s.get("FrameRate_Den")) {
                (Some(num), Some(den)) if den != "1" => format!("{value} ({num}/{den}) FPS"),
                _ => match s.get("SamplesPerFrame") {
                    Some(samples) => format!("{value} FPS ({samples} SPF)"),
                    None => format!("{value} FPS"),
                },
            },
            (_, "" | "Yes", _) => word(value).to_owned(),
            (_, unit, Some(_)) => format::with_unit(value, unit),
            _ => value.to_owned(),
        };
        add(kind, name, "", text);
    }
    for (name, value) in made {
        s.set_new(name, value);
    }
}
