//! Slow work, for threads: reading media files and small pictures of covers.

use eframe::egui::ColorImage;
use mediarust_core::{Report, files_below, open};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Covers are shown at this size at most.
pub const COVER: u32 = 160;

pub struct Analysed {
    pub path: PathBuf,
    pub report: Result<Report, String>,
    pub cover: Option<ColorImage>,
}

/// Reads files, and all files in folders. `found` gets each one as soon as it is there.
pub fn analyse(paths: &[PathBuf], cancelled: &AtomicBool, mut found: impl FnMut(Analysed)) {
    for path in paths {
        let files = match files_below(path) {
            Ok(files) => files,
            Err(error) => {
                let problem = format!("Cannot read {}: {error}", path.display());
                found(failed(path, problem));
                continue;
            }
        };
        for file in files {
            if cancelled.load(Relaxed) {
                return;
            }
            found(match open(&file) {
                Ok(mut report) => {
                    let covers = std::mem::take(&mut report.covers);
                    Analysed {
                        cover: covers.first().and_then(|c| small(&c.bytes)),
                        path: file,
                        report: Ok(report),
                    }
                }
                Err(error) => failed(&file, error.to_string()),
            });
        }
    }
}

fn failed(path: &Path, problem: String) -> Analysed {
    Analysed {
        path: path.to_owned(),
        report: Err(problem),
        cover: None,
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
