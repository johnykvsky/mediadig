//! Slow work, for threads: reading media files and small pictures of covers.

use eframe::egui::ColorImage;
use mediarust_core::{Report, files_below, open};
use std::collections::HashSet;
use std::io::Cursor;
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
    /// A file in a folder that is not a media file.
    Other,
    /// A folder that could not be read.
    Problem(String),
}

/// Reads files, and all files in folders, without covers.
pub fn scan(paths: &[PathBuf], cancelled: &AtomicBool, report: impl Fn(Event)) {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        match files_below(path) {
            Ok(found) => {
                // Named by the user: shown whatever it is.
                let named = found.first() == Some(path);
                let new = found.into_iter().filter(|file| seen.insert(file.clone()));
                files.extend(new.map(|file| (file, named)));
            }
            Err(error) => report(Event::Problem(format!(
                "Cannot read {}: {error}",
                path.display()
            ))),
        }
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
        let known = |report: &Arc<Report>| report.general().has("Format");
        if named || outcome.as_ref().map_or(true, known) {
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
