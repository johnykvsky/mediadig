//! Field names, codec ids and languages. The data comes from MediaInfoLib, see
//! `tools/make-data.py`.

use crate::model::Kind;
use std::collections::HashMap;
use std::sync::LazyLock;

pub struct Field {
    pub name: &'static str,
    pub unit: &'static str,
    /// Part of the usual text output.
    pub shown: bool,
    /// Part of JSON.
    pub exported: bool,
    pub label: &'static str,
}

struct Table {
    fields: Vec<Field>,
    by_name: HashMap<&'static str, usize>,
}

impl Table {
    fn parse(data: &'static str) -> Self {
        let fields: Vec<Field> = data
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(4, ';');
                let (name, unit, flags) = (parts.next()?, parts.next()?, parts.next()?);
                Some(Field {
                    name,
                    unit: unit.trim(),
                    shown: flags.starts_with('Y'),
                    exported: flags.ends_with('Y'),
                    label: parts.next()?,
                })
            })
            .collect();
        let names = fields.iter().enumerate();
        let by_name = names.map(|(at, field)| (field.name, at)).collect();
        Self { fields, by_name }
    }
}

static TABLES: LazyLock<[Table; 6]> = LazyLock::new(|| {
    [
        include_str!("../data/fields_general.csv"),
        include_str!("../data/fields_video.csv"),
        include_str!("../data/fields_audio.csv"),
        include_str!("../data/fields_text.csv"),
        include_str!("../data/fields_image.csv"),
        include_str!("../data/fields_menu.csv"),
    ]
    .map(Table::parse)
});

pub fn fields(kind: Kind) -> &'static [Field] {
    &TABLES[kind as usize].fields
}

pub fn field(kind: Kind, name: &str) -> Option<&'static Field> {
    let table = &TABLES[kind as usize];
    table.by_name.get(name).map(|&at| &table.fields[at])
}

#[derive(Clone, Copy)]
pub struct Codec {
    pub format: &'static str,
    pub hint: &'static str,
    pub info: &'static str,
}

type CodecKey = (&'static str, &'static str, &'static str);

static CODECS: LazyLock<HashMap<CodecKey, Codec>> = LazyLock::new(|| {
    let mut codecs = HashMap::new();
    for line in include_str!("../data/codec_ids.csv").lines() {
        let parts: Vec<&str> = line.splitn(6, ';').collect();
        if let [family, kind, id, format, hint, info] = parts[..] {
            let codec = Codec { format, hint, info };
            codecs.entry((family, kind, id)).or_insert(codec);
        }
    }
    codecs
});

/// What a codec id stands for. `family` is "Matroska", "Mpeg4" or "Riff".
pub fn codec(family: &str, kind: Kind, id: &str) -> Option<Codec> {
    CODECS.get(&(family, kind.name(), id)).copied()
}

static LANGUAGES: LazyLock<Vec<[&str; 3]>> = LazyLock::new(|| {
    include_str!("../data/languages.csv")
        .lines()
        .filter_map(|line| line.splitn(3, ';').collect::<Vec<_>>().try_into().ok())
        .collect()
});

/// "pol" becomes "pl"; tags such as "pt-BR" stay. Nothing for "undetermined".
pub fn language_code(code: &str) -> String {
    let code = code.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if code.is_empty() || code == "und" {
        return String::new();
    }
    let found = LANGUAGES.iter().find(|[three, ..]| *three == code);
    found.map_or(code, |[_, two, _]| *two).to_owned()
}

/// "pl" becomes "Polish" and "pt-BR" becomes "Portuguese (BR)".
pub fn language_name(code: &str) -> String {
    let (main, region) = code.split_once('-').unwrap_or((code, ""));
    let found = LANGUAGES
        .iter()
        .find(|[three, two, _]| *two == main || *three == main);
    match found {
        Some([.., name]) if region.is_empty() => (*name).to_owned(),
        Some([.., name]) => format!("{name} ({region})"),
        None => code.to_owned(),
    }
}

/// The long name of a format.
pub fn format_info(format: &str) -> &'static str {
    match format {
        "AVC" => "Advanced Video Codec",
        "SACD" => "Super Audio CD",
        "DST" => "Direct Stream Transfer",
        "HEVC" => "High Efficiency Video Coding",
        "VVC" => "Versatile Video Coding",
        "AV1" => "AOMedia Video 1",
        "AAC" => "Advanced Audio Codec",
        "AC-3" => "Audio Coding 3",
        "E-AC-3" => "Enhanced AC-3",
        "DTS" => "Digital Theater Systems",
        "FLAC" => "Free Lossless Audio Codec",
        "ALAC" => "Apple Lossless Audio Codec",
        "AVI" => "Audio Video Interleave",
        "GIF" => "Graphics Interchange Format",
        "PNG" => "Portable Network Graphic",
        "MLP" => "Meridian Lossless Packing",
        "MLP FBA" => "Meridian Lossless Packing FBA",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_have_short_codes_and_names() {
        assert_eq!(language_code("pol"), "pl");
        assert_eq!(language_code("und"), "");
        assert_eq!(language_name("pl"), "Polish");
        assert_eq!(language_name("pt-BR"), "Portuguese (BR)");
        assert_eq!(language_name("xyz"), "xyz");
    }

    #[test]
    fn every_table_is_filled() {
        for kind in Kind::ALL {
            assert!(fields(kind).len() > 50, "{kind:?}");
        }
        assert_eq!(field(Kind::Video, "Width").map(|f| f.unit), Some("pixel"));
        let avc = codec("Matroska", Kind::Video, "V_MPEG4/ISO/AVC");
        assert_eq!(avc.map(|c| c.format), Some("AVC"));
    }
}
