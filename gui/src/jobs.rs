//! Slow work, for threads: reading media files and small pictures of covers.

use eframe::egui::ColorImage;
use mediarust_core::{Kind, Report, open};
use std::collections::HashSet;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Covers are shown at this size at most.
pub const COVER: u32 = 160;

/// What is known about a file, or why it cannot be read.
pub type Outcome = Result<Arc<Report>, String>;

/// Reads one file, with its cover.
pub fn read(path: &Path) -> (Outcome, Option<ColorImage>) {
    match guarded(path) {
        Ok(mut report) => {
            let covers = std::mem::take(&mut report.covers);
            let cover = covers.first().and_then(|c| small(&c.bytes));
            (Ok(Arc::new(report)), cover)
        }
        Err(problem) => (Err(problem), None),
    }
}

/// A crash on one strange file must not end the reading of a whole folder.
fn guarded(path: &Path) -> Result<Report, String> {
    match std::panic::catch_unwind(|| open(path)) {
        Ok(result) => result.map_err(|error| error.to_string()),
        Err(_) => Err(format!("mediarust crashed on {}", path.display())),
    }
}

pub enum Event<'a> {
    /// How many files there are, before the first one is read.
    Found(usize),
    Read(&'a Path, Outcome),
    /// A file in a folder that is neither video nor audio.
    Other,
    /// A folder that could not be read.
    Problem(String),
}

/// Files in the order of their names. `deep` is for the folders inside as well.
///
/// Not `files_below`: a large disk can take minutes, so this can be cancelled, and it goes on
/// after a folder that cannot be read.
fn find(
    folder: &Path,
    deep: bool,
    cancelled: &AtomicBool,
    files: &mut Vec<PathBuf>,
    report: &impl Fn(Event),
) {
    let entries = std::fs::read_dir(folder).and_then(Iterator::collect::<io::Result<Vec<_>>>);
    let mut entries = match entries {
        Ok(entries) => entries,
        Err(error) => {
            let problem = format!("Cannot read {}: {error}", folder.display());
            return report(Event::Problem(problem));
        }
    };
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        if cancelled.load(Relaxed) {
            return;
        }
        let path = entry.path();
        // Links to folders are not followed: they can lead in circles.
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if deep {
                find(&path, deep, cancelled, files, report);
            }
        } else if path.is_file() {
            files.push(path);
        }
    }
}

/// Whether a file found in a folder is shown: only video and audio, not the posters, covers and
/// subtitles next to them. A damaged film without any tracks is shown as well.
fn belongs(report: &Report) -> bool {
    // Their moving pictures count as video, as in MediaInfo.
    if let None | Some("GIF" | "WebP") = report.general().get("Format") {
        return false;
    }
    let has = |kind| report.count(kind) > 0;
    let other = has(Kind::Image) || has(Kind::Text);
    has(Kind::Video) || has(Kind::Audio) || !other
}

/// Reads files, and the files in folders, without covers.
pub fn scan(paths: &[PathBuf], deep: bool, cancelled: &AtomicBool, report: impl Fn(Event)) {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        // Named by the user: shown whatever it is.
        let named = !path.is_dir();
        let mut found = Vec::new();
        if named {
            found.push(path.clone());
        } else {
            find(path, deep, cancelled, &mut found, &report);
        }
        let new = found.into_iter().filter(|file| seen.insert(file.clone()));
        files.extend(new.map(|file| (file, named)));
    }
    report(Event::Found(files.len()));
    for (file, named) in files {
        if cancelled.load(Relaxed) {
            return;
        }
        let outcome = guarded(&file).map(|mut report| {
            // They would fill the memory. Opening the file reads its cover again.
            report.covers = Vec::new();
            Arc::new(report)
        });
        if named || outcome.as_ref().map_or(true, |report| belongs(report)) {
            report(Event::Read(&file, outcome));
        } else {
            report(Event::Other);
        }
    }
}

/// `None` for formats we cannot draw and for pictures too large to be a cover.
fn small(bytes: &[u8]) -> Option<ColorImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes));
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8000);
    limits.max_image_height = Some(8000);
    reader.limits(limits);
    let picture = reader.with_guessed_format().ok()?.decode().ok()?;
    // Twice the size, for screens with high resolution.
    let picture = picture.thumbnail(COVER * 2, COVER * 2).to_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, picture.as_raw()))
}
