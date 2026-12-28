//! Reports as text, as JSON and through templates.

use crate::model::{Kind, Report, Stream};
use crate::tables;
use std::fmt::Write;

/// The usual list, one line for each value.
pub fn text(report: &Report, full: bool) -> String {
    let mut out = String::new();
    for (title, stream) in report.titles().iter().zip(&report.streams) {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(title);
        out.push('\n');
        for line in stream.lines(full) {
            // Values with several lines must not look like new fields.
            let value = line
                .value
                .replace("\r\n", " / ")
                .replace(['\r', '\n'], " / ");
            let _ = writeln!(out, "{:<40} : {value}", line.label);
        }
    }
    out
}

fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Names in JSON have letters, digits and "_" only.
fn key(name: &str) -> String {
    let name = name.replace("(s)", "s");
    let clean = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
    let name: String = name.chars().map(clean).collect();
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        return format!("_{name}");
    }
    name
}

/// "4043.856678" milliseconds become "4.043856678" seconds.
fn seconds(ms: &str) -> String {
    let decimals = ms.split_once('.').map_or(0, |(_, part)| part.len());
    match ms.parse::<f64>() {
        Ok(value) => format!("{:.*}", decimals + 3, value / 1000.0),
        Err(_) => ms.to_owned(),
    }
}

fn track(stream: &Stream, order: Option<usize>) -> String {
    let mut parts = vec![format!("\"@type\":{}", quoted(stream.kind.name()))];
    if let Some(order) = order {
        parts.push(format!("\"@typeorder\":\"{order}\""));
    }
    for (field, value) in stream.fields().filter(|(field, _)| field.exported) {
        let value = match field.unit {
            "ms" => seconds(value),
            _ => value.to_owned(),
        };
        parts.push(format!("{}:{}", quoted(&key(field.name)), quoted(&value)));
    }
    let mut extras: Vec<(String, Vec<String>)> = Vec::new();
    for extra in &stream.extras {
        let (name, value) = (key(&extra.name), quoted(&extra.value));
        match extras.iter_mut().find(|(n, _)| *n == name) {
            Some((_, values)) => values.push(value),
            None => extras.push((name, vec![value])),
        }
    }
    let extras: Vec<String> = extras
        .iter()
        .map(|(name, values)| match &values[..] {
            [one] => format!("{}:{one}", quoted(name)),
            many => format!("{}:[{}]", quoted(name), many.join(",")),
        })
        .collect();
    if !extras.is_empty() {
        parts.push(format!("\"extra\":{{{}}}", extras.join(",\n")));
    }
    format!("{{{}}}", parts.join(",\n"))
}

fn json_one(report: &Report) -> String {
    let mut seen = [0; Kind::ALL.len()];
    let tracks: Vec<String> = report
        .streams
        .iter()
        .map(|stream| {
            let seen = &mut seen[stream.kind as usize];
            *seen += 1;
            let several = report.count(stream.kind) > 1;
            track(stream, several.then_some(*seen))
        })
        .collect();
    format!(
        "{{\n\"creatingLibrary\":{{\"name\":\"mediarust\",\"version\":\"{}\"}},\n\
         \"media\":{{\"@ref\":{},\"track\":[{}]}}\n}}",
        env!("CARGO_PKG_VERSION"),
        quoted(&report.path.to_string_lossy()),
        tracks.join(",")
    )
}

/// The JSON of MediaInfo: an object for one file, a list for several.
pub fn json<'a>(reports: impl IntoIterator<Item = &'a Report>) -> String {
    let parts: Vec<String> = reports.into_iter().map(json_one).collect();
    match &parts[..] {
        [one] => format!("{one}\n"),
        many => format!("[\n{}\n]\n", many.join(",\n")),
    }
}

/// Text with `%Field%` for one kind of stream, such as `Video;%Width%x%Height%\n`.
pub struct Template(Vec<(Kind, String)>);

impl Template {
    /// One part, "Kind;text".
    pub fn parse(text: &str) -> Result<Self, String> {
        let (kind, body) = text
            .split_once(';')
            .ok_or_else(|| format!("\"{text}\" is not an output format or a template"))?;
        Ok(Self(vec![(parse_kind(kind)?, body.to_owned())]))
    }

    /// Several parts, one in each line of a file.
    pub fn parse_file(text: &str) -> Result<Self, String> {
        let lines = text.trim_start_matches('\u{feff}').lines();
        let mut parts = Vec::new();
        for line in lines.filter(|line| !line.trim().is_empty()) {
            parts.extend(Self::parse(line)?.0);
        }
        Ok(Self(parts))
    }

    pub fn render(&self, report: &Report) -> String {
        let mut out = String::new();
        for kind in Kind::ALL {
            for (_, body) in self.0.iter().filter(|(k, _)| *k == kind) {
                for stream in report.of(kind) {
                    out.push_str(&fill(body, stream));
                }
            }
        }
        out
    }
}

fn parse_kind(name: &str) -> Result<Kind, String> {
    let kind = Kind::ALL
        .into_iter()
        .find(|k| k.name().eq_ignore_ascii_case(name.trim()));
    kind.ok_or_else(|| {
        let known = Kind::ALL.map(Kind::name).join(", ");
        format!("unknown kind of stream \"{name}\"; known are {known}")
    })
}

/// A part in brackets is only written if all of its fields have a value.
fn fill(body: &str, stream: &Stream) -> String {
    // Private characters stand for the brackets that are meant as text.
    let body = body
        .replace("\\[", "\u{E000}")
        .replace("\\]", "\u{E001}")
        .replace("\\r\\n", "\n")
        .replace("\\n", "\n")
        .replace("\\t", "\t");
    let mut out = String::new();
    let mut rest = body.as_str();
    while let Some((before, after)) = rest.split_once('[') {
        let Some((optional, after)) = after.split_once(']') else {
            break;
        };
        out += &fields(before, stream).0;
        if let (text, Some(true)) = fields(optional, stream) {
            out += &text;
        }
        rest = after;
    }
    out += &fields(rest, stream).0;
    out
}

/// Also tells whether all fields have a value, or `None` if there are no fields.
fn fields(body: &str, stream: &Stream) -> (String, Option<bool>) {
    let mut out = String::new();
    let mut complete = None;
    let text = |part: &str| part.replace('\u{E000}', "[").replace('\u{E001}', "]");
    let mut rest = body;
    while let Some(start) = rest.find('%') {
        out += &text(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            rest = &rest[start..];
            break;
        };
        let name = &after[..end];
        let extra = || stream.extras.iter().find(|e| e.name == name);
        let value = stream.get(name).or_else(|| Some(&extra()?.value));
        if value.is_none() && !name.is_empty() && !is_name(name) {
            // Not a field, for example "50% of": keep the text.
            out.push('%');
            rest = after;
            continue;
        }
        let value = value.unwrap_or_default();
        out += value;
        complete = Some(complete.unwrap_or(true) && !value.is_empty());
        rest = &after[end + 1..];
    }
    (out + &text(rest), complete)
}

fn is_name(name: &str) -> bool {
    name.chars()
        .all(|c| c.is_alphanumeric() || "_/()-*".contains(c))
}

/// All fields that templates can use.
pub fn field_names() -> String {
    let mut out = String::new();
    for kind in Kind::ALL {
        let _ = writeln!(out, "{}", kind.name());
        for field in tables::fields(kind) {
            let _ = writeln!(out, "{:<40} : {}", field.name, field.label);
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn sample() -> Report {
        let mut report = Report::new(Path::new("a \"b\".mkv"));
        let mut video = Stream::new(Kind::Video);
        video.set("Width", 640);
        video.set("Duration", "4043.856678");
        video.extra("_00:00:00.000", "Opening");
        report.push(video);
        report
    }

    #[test]
    fn templates_fill_fields() {
        let template = Template::parse("video;%Width% px, 50% off%\\n").unwrap();
        assert_eq!(template.render(&sample()), "640 px, 50% off%\n");
        let unknown = Template::parse("Video;a%Nothing%b").unwrap();
        assert_eq!(unknown.render(&sample()), "ab");
        assert!(Template::parse("Film;%Width%").is_err());
        assert!(Template::parse("nonsense").is_err());
    }

    #[test]
    fn template_files_have_a_line_for_each_kind() {
        let template = Template::parse_file("Video;%Width%\\n\nGeneral;first\\n\n").unwrap();
        assert_eq!(template.render(&sample()), "first\n640\n");
    }

    #[test]
    fn json_is_escaped_and_uses_seconds() {
        let json = json(&[sample()]);
        assert!(json.contains(r#""@ref":"a \"b\".mkv""#));
        assert!(json.contains(r#""Duration":"4.043856678""#));
        assert!(json.contains(r#""_00_00_00_000":"Opening""#));
    }

    #[test]
    fn parts_in_brackets_need_all_their_fields() {
        let mut video = Stream::new(Kind::Video);
        video.set("Width", 640);
        for (template, text) in [
            ("a[ L=%Language%]b[ W=%Width%]c", "ab W=640c"),
            ("[x]y", "y"),
            ("[%Language% %Width%]", ""),
            ("\\[%Width%\\]", "[640]"),
            ("[%Width%", "[640"),
        ] {
            assert_eq!(fill(template, &video), text, "{template}");
        }
    }
}
