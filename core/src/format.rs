//! Numbers as people like to read them.

/// "1234567" becomes "1 234 567".
fn grouped(number: &str) -> String {
    let digits = number.find('.').unwrap_or(number.len());
    let mut out = String::new();
    for (at, c) in number.char_indices() {
        let left = digits.saturating_sub(at);
        if at > 0 && left > 0 && left.is_multiple_of(3) && !out.ends_with('-') {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

pub fn with_unit(value: &str, unit: &str) -> String {
    let plural = match unit {
        "fps" => return format!("{value} FPS"),
        "cd/m2" | "dB" | "Hz" => unit.to_owned(),
        _ if value == "1" => unit.to_owned(),
        _ => format!("{unit}s"),
    };
    format!("{} {plural}", grouped(value))
}

/// Bit rates and sampling rates: "1 178 kb/s", "44.1 kHz".
pub fn kilo(value: f64, unit: &str) -> String {
    let unit = if unit == "bps" { "b/s" } else { unit };
    let (scaled, prefix) = match value {
        v if v > 1e10 => (v / 1e9, "G"),
        v if v > 1e7 => (v / 1e6, "M"),
        v if v > 1e4 => (v / 1e3, "k"),
        v => return format!("{} {unit}", grouped(&format!("{v:.0}"))),
    };
    let text = match value as u64 {
        11_025 | 22_050 => format!("{scaled:.3}").trim_end_matches('0').to_owned(),
        88_200 | 176_400 | 352_800 | 705_600 | 1_411_200 => format!("{scaled:.1}"),
        _ if scaled > 100.0 => format!("{scaled:.0}"),
        _ => format!("{scaled:.1}"),
    };
    format!("{} {prefix}{unit}", grouped(&text))
}

/// A size with `digits` significant digits: "1.02 MiB".
pub fn size(bytes: f64, digits: usize) -> String {
    const UNITS: [&str; 6] = ["Bytes", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let (mut value, mut unit) = (bytes, 0);
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let before = match value {
        v if v >= 100.0 => 3,
        v if v >= 10.0 => 2,
        _ => 1,
    };
    let decimals = digits.saturating_sub(before);
    match (unit, value == 1.0) {
        (0, true) => "1 Byte".to_owned(),
        (0, false) if value.fract() == 0.0 => format!("{value:.0} Bytes"),
        _ => format!(
            "{} {}",
            grouped(&format!("{value:.decimals$}")),
            UNITS[unit]
        ),
    }
}

pub fn whole(number: f64) -> String {
    format!("{number:.0}")
}

/// Two largest parts: "1 h 2 min", "4 s 32 ms".
pub fn duration(ms: f64) -> String {
    let sign = if ms <= -1.0 { "-" } else { "" };
    let ms = ms.abs() as u64;
    let (hours, minutes) = (ms / 3_600_000, ms / 60_000 % 60);
    let (seconds, rest) = (ms / 1000 % 60, ms % 1000);
    if hours > 0 {
        format!("{sign}{hours} h {minutes} min")
    } else if minutes > 0 {
        format!("{sign}{minutes} min {seconds} s")
    } else if seconds > 0 {
        format!("{sign}{seconds} s {rest} ms")
    } else {
        format!("{sign}{rest} ms")
    }
}

/// All parts: "1 h 2 min 3 s 4 ms".
pub fn duration_long(ms: f64) -> String {
    let whole = ms.abs() as u64;
    let parts = [
        (whole / 3_600_000, "h"),
        (whole / 60_000 % 60, "min"),
        (whole / 1000 % 60, "s"),
        (whole % 1000, "ms"),
    ];
    let first = parts.iter().position(|(n, _)| *n > 0).unwrap_or(3);
    let parts: Vec<String> = parts[first..]
        .iter()
        .map(|(n, unit)| format!("{n} {unit}"))
        .collect();
    let sign = if ms <= -1.0 { "-" } else { "" };
    format!("{sign}{}", parts.join(" "))
}

/// "01:02:03.004"
pub fn clock(ms: f64) -> String {
    let sign = if ms <= -1.0 { "-" } else { "" };
    let ms = ms.abs() as u64;
    let (hours, minutes) = (ms / 3_600_000, ms / 60_000 % 60);
    let (seconds, rest) = (ms / 1000 % 60, ms % 1000);
    format!("{sign}{hours:02}:{minutes:02}:{seconds:02}.{rest:03}")
}

/// "01:02:03:12", the last part being the frame.
pub fn clock_frames(ms: f64, rate: f64) -> String {
    let base = rate.round().max(1.0) as u64;
    let frames = (ms.abs() * rate / 1000.0).round() as u64;
    let seconds = frames / base;
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    format!(
        "{hours:02}:{minutes:02}:{:02}:{:02}",
        seconds % 60,
        frames % base
    )
}

pub fn aspect_ratio(ratio: f64) -> String {
    const NAMES: [(f64, f64, &str, &str); 12] = [
        (1.23, 1.27, "5", "4"),
        (1.30, 1.37, "4", "3"),
        (1.45, 1.55, "3", "2"),
        (1.55, 1.65, "16", "10"),
        (1.65, 1.70, "5", "3"),
        (1.74, 1.82, "16", "9"),
        (1.82, 1.88, "1.85", "1"),
        (2.15, 2.22, "2.2", "1"),
        (2.23, 2.30, "2.25", "1"),
        (2.30, 2.37, "2.35", "1"),
        (2.37, 2.395, "2.39", "1"),
        (2.395, 2.45, "2.40", "1"),
    ];
    let portrait = ratio < 1.0;
    let wide = if portrait { 1.0 / ratio } else { ratio };
    match NAMES
        .iter()
        .find(|(from, to, ..)| (*from..*to).contains(&wide))
    {
        Some((.., a, b)) if portrait => format!("{b}:{a}"),
        Some((.., a, b)) => format!("{a}:{b}"),
        None => format!("{ratio:.3}"),
    }
}

/// "2026-12-24 10:20:30 UTC" from seconds since 1970.
pub fn date(seconds: i64) -> String {
    let (days, second) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Days to a date: the year starts in March, so that leap days come last.
    let days = days + 719_468;
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        second / 3600,
        second / 60 % 60,
        second % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates() {
        assert_eq!(kilo(1_177_878.0, "bps"), "1 178 kb/s");
        assert_eq!(kilo(108.0, "bps"), "108 b/s");
        assert_eq!(kilo(12_345_678.0, "bps"), "12.3 Mb/s");
        assert_eq!(kilo(48_000.0, "Hz"), "48.0 kHz");
        assert_eq!(kilo(22_050.0, "Hz"), "22.05 kHz");
    }

    #[test]
    fn sizes() {
        assert_eq!(size(101.0, 3), "101 Bytes");
        assert_eq!(size(457_374.0, 3), "447 KiB");
        assert_eq!(size(1_072_510_296.0, 3), "1 023 MiB");
        assert_eq!(size(1_173_718.0, 3), "1.12 MiB");
    }

    #[test]
    fn times() {
        assert_eq!(duration(4032.0), "4 s 32 ms");
        assert_eq!(duration(3_725_000.0), "1 h 2 min");
        assert_eq!(duration(-21.0), "-21 ms");
        assert_eq!(clock(3_725_004.0), "01:02:05.004");
        assert_eq!(clock_frames(4004.0, 30_000.0 / 1001.0), "00:00:04:00");
    }

    #[test]
    fn numbers_and_ratios() {
        assert_eq!(with_unit("1280", "pixel"), "1 280 pixels");
        assert_eq!(with_unit("1", "channel"), "1 channel");
        assert_eq!(aspect_ratio(1.778), "16:9");
        assert_eq!(aspect_ratio(0.5625), "9:16");
        assert_eq!(aspect_ratio(1.0), "1.000");
    }

    #[test]
    fn dates() {
        assert_eq!(date(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(date(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(date(1_798_404_630), "2026-12-27 20:50:30 UTC");
    }
}
