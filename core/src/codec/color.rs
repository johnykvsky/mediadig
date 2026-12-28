//! Colour description and HDR metadata, common to all video formats.

use crate::bits::{Bits, be16, be32};
use crate::model::Stream;

#[derive(Clone, Copy, PartialEq)]
pub enum From {
    Container,
    Stream,
}

fn primaries(code: u32) -> &'static str {
    match code {
        1 => "BT.709",
        4 => "BT.470 System M",
        5 => "BT.601 PAL",
        6 => "BT.601 NTSC",
        7 => "SMPTE 240M",
        8 => "Generic film",
        9 => "BT.2020",
        10 => "XYZ",
        11 => "DCI P3",
        12 => "Display P3",
        22 => "EBU Tech 3213",
        _ => "",
    }
}

fn transfer(code: u32) -> &'static str {
    match code {
        1 => "BT.709",
        4 => "BT.470 System M",
        5 => "BT.470 System B/G",
        6 => "BT.601",
        7 => "SMPTE 240M",
        8 => "Linear",
        9 => "Logarithmic (100:1)",
        10 => "Logarithmic (316.22777:1)",
        11 => "xvYCC",
        12 => "BT.1361",
        13 => "sRGB/sYCC",
        14 => "BT.2020 (10-bit)",
        15 => "BT.2020 (12-bit)",
        16 => "PQ",
        17 => "SMPTE 428M",
        18 => "HLG",
        _ => "",
    }
}

fn matrix(code: u32) -> &'static str {
    match code {
        0 => "Identity",
        1 => "BT.709",
        4 => "FCC 73.682",
        5 => "BT.470 System B/G",
        6 => "BT.601",
        7 => "SMPTE 240M",
        8 => "YCgCo",
        9 => "BT.2020 non-constant",
        10 => "BT.2020 constant",
        11 => "Y'D'zD'x",
        12 => "Chromaticity-derived non-constant",
        13 => "Chromaticity-derived constant",
        14 => "ICtCp",
        15 => "IPT-PQ-C2",
        _ => "",
    }
}

/// Fills a value and where it comes from.
fn sourced(s: &mut Stream, name: &'static str, source: &'static str, value: &str, from: From) {
    if value.is_empty() {
        return;
    }
    let label = match from {
        From::Container => "Container",
        From::Stream => "Stream",
    };
    if s.is(name, value) && s.is(source, "Container") && from == From::Stream {
        s.set(source, "Container / Stream");
    } else if !s.has(name) {
        s.set(name, value);
        s.set(source, label);
    }
}

pub fn range(s: &mut Stream, full: bool, from: From) {
    let value = if full { "Full" } else { "Limited" };
    sourced(s, "colour_range", "colour_range_Source", value, from);
}

pub fn description(s: &mut Stream, codes: [u32; 3], from: From) {
    let present = "colour_description_present";
    sourced(s, present, "colour_description_present_Source", "Yes", from);
    let [p, t, m] = codes;
    let name = primaries(p);
    sourced(s, "colour_primaries", "colour_primaries_Source", name, from);
    let (field, source) = (
        "transfer_characteristics",
        "transfer_characteristics_Source",
    );
    sourced(s, field, source, transfer(t), from);
    let (field, source) = ("matrix_coefficients", "matrix_coefficients_Source");
    sourced(s, field, source, matrix(m), from);
    if m == 0 {
        s.set("ColorSpace", "RGB");
    }
}

/// Chromaticity in units of 1/50000 as x, y pairs, luminance in 1/10000 cd/m2.
pub fn mastering(s: &mut Stream, points: [u16; 8], max: u32, min: u32, from: From) {
    const KNOWN: [(&str, [u16; 8]); 4] = [
        // Green, blue, red, white point.
        (
            "BT.709",
            [15000, 30000, 7500, 3000, 32000, 16500, 15635, 16450],
        ),
        (
            "BT.2020",
            [8500, 39850, 6550, 2300, 35400, 14600, 15635, 16450],
        ),
        (
            "DCI P3",
            [13250, 34500, 7500, 3000, 34000, 16000, 15700, 17550],
        ),
        (
            "Display P3",
            [13250, 34500, 7500, 3000, 34000, 16000, 15635, 16450],
        ),
    ];
    if points.iter().all(|&p| p == 0) && max == 0 {
        return;
    }
    // Some files have red first: blue has small values, green more y than x.
    let mut colors = [
        [points[0], points[1]],
        [points[2], points[3]],
        [points[4], points[5]],
    ];
    colors.sort_by_key(|[x, y]| match (x, y) {
        (x, y) if *x < 17500 && *y < 17500 => 1,
        (x, y) if y >= x => 0,
        _ => 2,
    });
    let sorted: Vec<u16> = colors.iter().flatten().copied().collect();
    let close = |a: u16, b: u16, by: u16| a.abs_diff(b) <= by;
    let known = KNOWN.iter().find(|(_, p)| {
        sorted.iter().zip(p).all(|(a, b)| close(*a, *b, 25))
            && close(points[6], p[6], 3)
            && close(points[7], p[7], 3)
    });
    let at = |i: usize| format!("{:.6}", f64::from(sorted[i]) / 50_000.0);
    let name = match known {
        Some((name, _)) => (*name).to_owned(),
        None => format!(
            "R: x={} y={}, G: x={} y={}, B: x={} y={}, White point: x={:.6} y={:.6}",
            at(4),
            at(5),
            at(0),
            at(1),
            at(2),
            at(3),
            f64::from(points[6]) / 50_000.0,
            f64::from(points[7]) / 50_000.0,
        ),
    };
    let (max, min) = (f64::from(max) / 10_000.0, f64::from(min) / 10_000.0);
    let max = match max.fract() == 0.0 {
        true => format!("{max:.0}"),
        false => format!("{max:.4}"),
    };
    let luminance = format!("min: {min:.4} cd/m2, max: {max} cd/m2");
    let (field, source) = (
        "MasteringDisplay_ColorPrimaries",
        "MasteringDisplay_ColorPrimaries_Source",
    );
    sourced(s, field, source, &name, from);
    let (field, source) = (
        "MasteringDisplay_Luminance",
        "MasteringDisplay_Luminance_Source",
    );
    sourced(s, field, source, &luminance, from);
    s.set_new("MasteringDisplay_Luminance_Min", format!("{min:.4}"));
    s.set_new("MasteringDisplay_Luminance_Max", max);
    add_format(s, "SMPTE ST 2086", "HDR10");
}

/// The 24 bytes used by HEVC and MP4.
pub fn mastering_bytes(s: &mut Stream, bytes: &[u8], from: From) -> Option<()> {
    let mut points = [0; 8];
    for (at, point) in points.iter_mut().enumerate() {
        *point = be16(bytes, at * 2)?;
    }
    mastering(s, points, be32(bytes, 16)?, be32(bytes, 20)?, from);
    Some(())
}

pub fn light_level(s: &mut Stream, max: u32, average: u32, from: From) {
    if max > 0 {
        sourced(s, "MaxCLL", "MaxCLL_Source", &max.to_string(), from);
    }
    if average > 0 {
        let average = average.to_string();
        sourced(s, "MaxFALL", "MaxFALL_Source", &average, from);
    }
}

/// Several HDR formats can be in one stream; the first is the main one.
fn add_format(s: &mut Stream, format: &str, compatibility: &'static str) {
    match s.get("HDR_Format").map(str::to_owned) {
        None => {
            s.set("HDR_Format", format);
            s.set("HDR_Format_Compatibility", compatibility);
        }
        Some(old) if old.contains(format) => {}
        // Dolby Vision tells its compatibility itself.
        Some(old) if old.starts_with("Dolby") => {}
        Some(old) => s.set("HDR_Format", format!("{old} / {format}")),
    }
}

/// T.35 message: HDR10+ has the codes of Samsung.
pub fn t35(s: &mut Stream, message: &[u8]) {
    if message.starts_with(&[0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04])
        && !s.get("HDR_Format").is_some_and(|f| f.contains("2094"))
    {
        s.remove("HDR_Format");
        add_format(s, "SMPTE ST 2094 App 4", "HDR10+");
    }
}

/// Dolby Vision configuration box.
pub fn dolby_vision(s: &mut Stream, bytes: &[u8]) -> Option<()> {
    let mut b = Bits::new(bytes);
    let (major, minor) = (b.u(8)?, b.u(8)?);
    if major == 0 || major > 3 {
        return None;
    }
    let (profile, level) = (b.u(7)?, b.u(6)?);
    let layers = [(b.flag()?, "RPU"), (b.flag()?, "EL"), (b.flag()?, "BL")];
    let compatibility = b.u(4)?;
    let prefix = match profile {
        0 => "dvav.per",
        1 => "dvav.pen",
        2 => "dvhe.der",
        3 => "dvhe.den",
        4 => "dvhe.dtr",
        5 => "dvhe.stn",
        6 => "dvhe.dth",
        7 => "dvhe.dtb",
        8 => "dvhe.st",
        9 => "dvav.se",
        10 => "dav1",
        _ => "dvhe",
    };
    s.set("HDR_Format", "Dolby Vision");
    s.set("HDR_Format_Version", format!("{major}.{minor}"));
    s.set("HDR_Format_Profile", format!("{prefix}.{profile:02}"));
    s.set("HDR_Format_Level", format!("{level:02}"));
    let present = [layers[2], layers[1], layers[0]];
    let present: Vec<&str> = present.iter().filter(|l| l.0).map(|l| l.1).collect();
    s.set("HDR_Format_Settings", present.join("+"));
    s.remove("HDR_Format_Compatibility");
    let compatible = match compatibility {
        1 => "HDR10",
        2 => "SDR",
        4 => "HLG",
        6 => "Blu-ray",
        _ => "",
    };
    s.set("HDR_Format_Compatibility", compatible);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    #[test]
    fn primaries_are_recognised_in_any_order() {
        let mut s = Stream::new(Kind::Video);
        let points = [34000, 16000, 13250, 34500, 7500, 3000, 15635, 16450];
        mastering(&mut s, points, 10_000_000, 1, From::Stream);
        let get = |name| s.get(name);
        assert_eq!(get("MasteringDisplay_ColorPrimaries"), Some("Display P3"));
        let luminance = "min: 0.0001 cd/m2, max: 1000 cd/m2";
        assert_eq!(get("MasteringDisplay_Luminance"), Some(luminance));
        assert_eq!(get("HDR_Format_Compatibility"), Some("HDR10"));
    }

    #[test]
    fn dolby_vision_profile_8() {
        let mut s = Stream::new(Kind::Video);
        // Version 1.0, profile 8, level 6, RPU and base layer, compatible with HDR10.
        let bytes = [1, 0, 0b0001_0000, 0b0011_0101, 0b0001_0000];
        dolby_vision(&mut s, &bytes).unwrap();
        assert_eq!(s.get("HDR_Format_Profile"), Some("dvhe.st.08"));
        assert_eq!(s.get("HDR_Format_Level"), Some("06"));
        assert_eq!(s.get("HDR_Format_Settings"), Some("BL+RPU"));
        assert_eq!(s.get("HDR_Format_Compatibility"), Some("HDR10"));
    }
}
