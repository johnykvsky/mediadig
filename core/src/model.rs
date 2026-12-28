//! What is known about a file: one general stream and one for each track.

use crate::tables::{self, Field};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    General,
    Video,
    Audio,
    Text,
    Image,
    Menu,
}

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::General,
        Self::Video,
        Self::Audio,
        Self::Text,
        Self::Image,
        Self::Menu,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Text => "Text",
            Self::Image => "Image",
            Self::Menu => "Menu",
        }
    }
}

/// A value without a place in the field tables, such as a chapter or an unusual tag.
#[derive(Clone, Debug, PartialEq)]
pub struct Extra {
    pub name: String,
    pub value: String,
    /// Label and value for people. `None`: only in JSON and full output.
    pub shown: Option<(String, String)>,
}

/// One line for people to read.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Debug)]
pub struct Stream {
    pub kind: Kind,
    /// Name from the field table and value, in the order they were found.
    values: Vec<(&'static str, String)>,
    pub extras: Vec<Extra>,
}

impl Stream {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            values: Vec::new(),
            extras: Vec::new(),
        }
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        let found = self.values.iter().find(|(n, _)| *n == name);
        found.map(|(_, value)| value.as_str())
    }

    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn is(&self, name: &str, value: &str) -> bool {
        self.get(name) == Some(value)
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        self.get(name)?.parse().ok()
    }

    /// Fills a field, replacing what was there. Empty values are ignored.
    pub(crate) fn set(&mut self, name: &'static str, value: impl ToString) {
        let value = value.to_string();
        debug_assert!(
            tables::field(self.kind, name).is_some(),
            "no field {name} in {:?}",
            self.kind
        );
        if value.is_empty() {
            return;
        }
        match self.values.iter_mut().find(|(n, _)| *n == name) {
            Some((_, old)) => *old = value,
            None => self.values.push((name, value)),
        }
    }

    /// Fills a field only if it is still empty.
    pub(crate) fn set_new(&mut self, name: &'static str, value: impl ToString) {
        if !self.has(name) {
            self.set(name, value);
        }
    }

    pub(crate) fn remove(&mut self, name: &str) {
        self.values.retain(|(n, _)| *n != name);
    }

    /// An extra value that is shown to people as it is.
    pub(crate) fn extra(&mut self, name: &str, value: impl ToString) {
        let value = value.to_string();
        self.extra_as(name, &value, Some((name.to_owned(), value.clone())));
    }

    pub(crate) fn extra_as(&mut self, name: &str, value: &str, shown: Option<(String, String)>) {
        if value.is_empty()
            || self
                .extras
                .iter()
                .any(|e| e.name == name && e.value == value)
        {
            return;
        }
        self.extras.push(Extra {
            name: name.to_owned(),
            value: value.to_owned(),
            shown,
        });
    }

    /// The filled fields in the order of the table.
    pub(crate) fn fields(&self) -> impl Iterator<Item = (&'static Field, &str)> {
        let table = tables::fields(self.kind).iter();
        table.filter_map(|field| Some((field, self.get(field.name)?)))
    }

    /// The usual lines, or all known values.
    pub fn lines(&self, full: bool) -> Vec<Line> {
        let mut lines = Vec::new();
        for (field, value) in self.fields() {
            if !full && !field.shown {
                continue;
            }
            let value = match field.name {
                "Format_Level" | "Format_Tier" if self.has("Format_Profile") => continue,
                "Format_Profile" => self.profile(value),
                "Format_Version" if value.starts_with(|c: char| c.is_ascii_digit()) => {
                    format!("Version {value}")
                }
                _ => value.to_owned(),
            };
            let label = field.label.to_owned();
            lines.push(Line { label, value });
        }
        for extra in &self.extras {
            match &extra.shown {
                Some((label, value)) => lines.push(Line {
                    label: label.clone(),
                    value: value.clone(),
                }),
                None if full => lines.push(Line {
                    label: extra.name.clone(),
                    value: extra.value.clone(),
                }),
                None => {}
            }
        }
        lines
    }

    /// Profile, level and tier in one: "Main 10@L3.1@Main".
    fn profile(&self, profile: &str) -> String {
        let level = match self.get("Format_Level") {
            // Levels with names, as in MPEG-2, stand on their own.
            Some(level) if level.starts_with(|c: char| c.is_ascii_digit()) => format!("@L{level}"),
            Some(level) => format!("@{level}"),
            None => String::new(),
        };
        let tier = self.get("Format_Tier").map(|tier| format!("@{tier}"));
        format!("{profile}{level}{}", tier.unwrap_or_default())
    }
}

/// A picture stored in the file.
#[derive(Clone)]
pub struct Cover {
    pub bytes: Vec<u8>,
}

/// All that was found in one file.
#[derive(Clone)]
pub struct Report {
    pub path: PathBuf,
    /// The general stream comes first.
    pub streams: Vec<Stream>,
    pub covers: Vec<Cover>,
}

impl Report {
    pub(crate) fn new(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
            streams: vec![Stream::new(Kind::General)],
            covers: Vec::new(),
        }
    }

    pub fn general(&self) -> &Stream {
        &self.streams[0]
    }

    pub(crate) fn general_mut(&mut self) -> &mut Stream {
        &mut self.streams[0]
    }

    pub fn of(&self, kind: Kind) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(move |s| s.kind == kind)
    }

    pub fn count(&self, kind: Kind) -> usize {
        self.of(kind).count()
    }

    pub(crate) fn push(&mut self, stream: Stream) {
        self.streams.push(stream);
    }

    /// Titles for the streams: "Audio", or "Audio #2" if there are several.
    pub fn titles(&self) -> Vec<String> {
        let mut seen = [0; Kind::ALL.len()];
        let title = |stream: &Stream| {
            seen[stream.kind as usize] += 1;
            match self.count(stream.kind) {
                1 => stream.kind.name().to_owned(),
                _ => format!("{} #{}", stream.kind.name(), seen[stream.kind as usize]),
            }
        };
        self.streams.iter().map(title).collect()
    }
}
