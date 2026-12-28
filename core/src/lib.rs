//! Reads technical details and tags of media files, with the field names of MediaInfo.
//!
//! ```no_run
//! let report = mediarust_core::open("film.mkv".as_ref())?;
//! print!("{}", mediarust_core::output::text(&report, false));
//! # Ok::<(), mediarust_core::Error>(())
//! ```

mod bits;
mod codec;
mod container;
mod exif;
mod finish;
mod format;
mod image;
mod model;
pub mod output;
mod source;
mod subtitle;
mod tables;
mod tags;

pub use model::{Cover, Extra, Kind, Line, Report, Stream};

use source::Source;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot open {}: {error}", path.display())]
    Open { path: PathBuf, error: io::Error },
    #[error("{} is not a file", .0.display())]
    NotAFile(PathBuf),
}

/// Reads one file. A file of an unknown format gives a report with its name and size only.
pub fn open(path: &Path) -> Result<Report, Error> {
    let failed = |error| Error::Open {
        path: path.to_owned(),
        error,
    };
    // Before opening: that would wait forever on a named pipe.
    let metadata = std::fs::metadata(path).map_err(failed)?;
    if !metadata.is_file() {
        return Err(Error::NotAFile(path.to_owned()));
    }
    let file = File::open(path).map_err(failed)?;
    let source = Source::file(file).map_err(failed)?;
    let modified = metadata.modified().ok();
    let modified = modified.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    let modified = modified.map(|time| time.as_secs() as i64);
    Ok(read(path, &source, modified))
}

fn part(name: Option<&std::ffi::OsStr>) -> std::borrow::Cow<'_, str> {
    name.unwrap_or_default().to_string_lossy()
}

fn read(path: &Path, source: &Source, modified: Option<i64>) -> Report {
    let mut report = Report::new(path);
    let general = report.general_mut();
    general.set("CompleteName", path.to_string_lossy());
    let folder = path.parent().unwrap_or(Path::new(""));
    general.set("FolderName", folder.to_string_lossy());
    general.set("FileNameExtension", part(path.file_name()));
    general.set("FileName", part(path.file_stem()));
    general.set("FileExtension", part(path.extension()));
    general.set("FileSize", source.len());
    if let Some(modified) = modified {
        general.set("File_Modified_Date", format::date(modified));
    }
    container::parse(source, &mut report);
    report.streams.sort_by_key(|s| s.kind as usize);
    finish::finish(&mut report);
    report
}

/// All files below a folder in the order of their names; a file gives itself.
pub fn files_below(path: &Path) -> io::Result<Vec<PathBuf>> {
    if !path.is_dir() {
        return Ok(vec![path.to_owned()]);
    }
    let mut entries: Vec<_> = std::fs::read_dir(path)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut files = Vec::new();
    for entry in entries {
        // Links to folders are not followed: they can lead in circles.
        let kind = entry.file_type()?;
        if kind.is_dir() {
            files.extend(files_below(&entry.path())?);
        } else if entry.path().is_file() {
            files.push(entry.path());
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests;
