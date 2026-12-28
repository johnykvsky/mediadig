//! The window. The reading of media files is in `mediarust-core`.

mod app;
mod atomic_file;
mod jobs;
mod summary;
mod theme;

use eframe::egui::ViewportBuilder;
use std::path::PathBuf;

/// Also the name of the .desktop file and its StartupWMClass, so that desktops
/// find the icon.
const APP_ID: &str = "mediarust";

/// For X11. Wayland takes the icon from the .desktop file. Made by `make icon`.
const ICON: &[u8] = include_bytes!("../data/mediarust.png");

fn main() -> eframe::Result {
    // `args()` would panic on a file name that is not UTF-8.
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if let [only] = &paths[..]
        && only.as_os_str() == "--version"
    {
        println!("mediarust-gui {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("mediarust")
            .with_app_id(APP_ID)
            // An empty one keeps egui's own away.
            .with_icon(eframe::icon_data::from_png_bytes(ICON).unwrap_or_default())
            .with_inner_size([1000.0, 700.0])
            .with_min_inner_size([480.0, 320.0]),
        ..Default::default()
    };
    eframe::run_native(
        APP_ID,
        options,
        Box::new(move |cc| {
            let mut app = app::App::new(&cc.egui_ctx, paths);
            app.follow_theme();
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_window_icon_can_be_read() {
        let icon = eframe::icon_data::from_png_bytes(super::ICON).unwrap();
        assert_eq!((icon.width, icon.height), (128, 128));
    }
}
