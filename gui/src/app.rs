//! What the window shows. Slow work happens on other threads, see `jobs`.

use crate::jobs::{self, Outcome};
use crate::summary::{self, Card};
use crate::{atomic_file, theme};
use eframe::egui::{
    self, Align, Align2, Button, CentralPanel, CollapsingHeader, Color32, ColorImage, Context,
    FontDefinitions, FontId, Frame, Grid, Id, Key, KeyboardShortcut, Label, LayerId, Layout, Modal,
    Modifiers, Order, Panel, Response, RichText, ScrollArea, Sides, TextEdit, TextStyle,
    TextureHandle, TextureOptions, Ui, ViewportCommand,
};
use egui_phosphor::regular as icon;
use folder::{Action, Folder};
use mediarust_core::{Line, Report, output};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

mod folder;
#[cfg(test)]
mod tests;

const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const OPEN_FOLDER: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::O);
const FIND: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::F);
const COPY: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::C);

const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));

/// What background jobs send.
enum News {
    /// The answer of a file dialog, empty if it was cancelled.
    Picked(Vec<PathBuf>),
    One(PathBuf),
    /// A folder, or several files.
    Many(Vec<PathBuf>),
    Problem(String),
    /// The last message: a job that ends without it has crashed.
    End,
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Summary,
    Tree,
    Text,
}

#[derive(Clone, Copy)]
enum Export {
    Text,
    Json,
}

#[derive(Clone, Copy)]
enum Dialog {
    About,
    Folder,
}

/// The file on the screen.
struct File {
    path: PathBuf,
    /// `None` until it is read for the first time.
    report: Option<Outcome>,
    cover: Option<TextureHandle>,
    loading: Option<Receiver<(Outcome, Option<ColorImage>)>>,
}

impl File {
    /// One from a folder has a report already. It is read again, for its cover, and as it
    /// may have changed.
    fn open(ctx: &Context, path: PathBuf, report: Option<Outcome>) -> Self {
        let (sender, loading) = channel();
        let (ctx, file) = (ctx.clone(), path.clone());
        std::thread::spawn(move || {
            let _ = sender.send(jobs::read(&file));
            ctx.request_repaint();
        });
        Self {
            path,
            report,
            cover: None,
            loading: Some(loading),
        }
    }

    fn report(&self) -> Option<&Arc<Report>> {
        self.report.as_ref()?.as_ref().ok()
    }

    /// Whether the report is a new one.
    fn receive(&mut self, ctx: &Context) -> bool {
        let Some(loading) = &self.loading else {
            return false;
        };
        let (report, cover) = match loading.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                (Err("Something went wrong inside mediarust.".into()), None)
            }
        };
        self.loading = None;
        self.report = Some(report);
        self.cover = cover.map(|c| ctx.load_texture("cover", c, TextureOptions::LINEAR));
        true
    }
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

/// The file on the screen, prepared for drawing. Made again only when the report or one of
/// the first fields is different.
struct Shown {
    full: bool,
    search: String,
    cards: Vec<Card>,
    groups: Vec<(String, Vec<Line>)>,
    text: String,
}

pub struct App {
    ctx: Context,
    system: Option<theme::System>,
    jobs: Vec<Receiver<News>>,
    /// Only one file dialog at a time.
    picking: bool,
    file: Option<File>,
    folder: Option<Folder>,
    /// The row in `folder` that `file` came from.
    place: Option<usize>,
    title: String,
    view: View,
    full: bool,
    search: String,
    shown: Option<Shown>,
    problem: Option<String>,
    dialog: Option<Dialog>,
    /// Whether something had the focus after the last frame.
    focused: bool,
}

impl App {
    pub fn new(ctx: &Context, paths: Vec<PathBuf>) -> Self {
        let mut fonts = FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        ctx.set_fonts(fonts);
        let mut app = Self {
            ctx: ctx.clone(),
            system: None,
            jobs: Vec::new(),
            picking: false,
            file: None,
            folder: None,
            place: None,
            title: String::new(),
            view: View::Summary,
            full: false,
            search: String::new(),
            shown: None,
            problem: None,
            dialog: None,
            focused: false,
        };
        app.add(paths);
        app
    }

    /// Not in `new`, so that tests do not depend on the desktop.
    pub fn follow_theme(&mut self) {
        self.system = Some(theme::System::follow(&self.ctx));
    }

    /// Runs slow work on a thread of its own and wakes the window for each message.
    fn start(&mut self, job: impl FnOnce(&dyn Fn(News)) + Send + 'static) {
        let (sender, receiver) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let send = |news| {
                let _ = sender.send(news);
                ctx.request_repaint();
            };
            job(&send);
            send(News::End);
        });
        self.jobs.push(receiver);
    }

    /// One file is shown, anything else goes into the table.
    fn add(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        // A slow disk must not stop the window.
        self.start(move |send| {
            send(match <[PathBuf; 1]>::try_from(paths) {
                Ok([path]) if !path.is_dir() => News::One(path),
                Ok(folder) => News::Many(folder.into()),
                Err(paths) => News::Many(paths),
            });
        });
    }

    fn open(&mut self, path: PathBuf, report: Option<Outcome>) {
        self.file = Some(File::open(&self.ctx, path, report));
        self.place = None;
        self.shown = None;
        self.dialog = None;
        // Some of the window may be drawn already in this frame.
        self.ctx.request_repaint();
    }

    fn open_from_folder(&mut self, row: usize) {
        if let Some(folder) = &mut self.folder {
            folder.go_to(row);
            let row_data = &folder.rows[row];
            let (path, report) = (row_data.path.clone(), row_data.report.clone());
            self.open(path, Some(report));
            self.place = Some(row);
        }
    }

    fn read_folder(&mut self, paths: Vec<PathBuf>, deep: bool) {
        self.place = None;
        // First stop the old one: it reads the disk.
        self.folder = None;
        self.folder = Some(Folder::new(&self.ctx, paths, deep));
        self.show(Dialog::Folder);
    }

    /// The files before and after the one on the screen, if it is from a folder.
    fn neighbours(&self) -> [Option<usize>; 2] {
        match (&self.folder, self.place) {
            (Some(folder), Some(place)) => folder.neighbours(place),
            _ => [None, None],
        }
    }

    fn show(&mut self, dialog: Dialog) {
        self.dialog = Some(dialog);
        self.ctx.request_repaint();
    }

    fn pick(&mut self, folder: bool) {
        if self.picking {
            return;
        }
        self.picking = true;
        self.start(move |send| {
            let dialog = rfd::FileDialog::new();
            let picked = if folder {
                dialog.pick_folder().map(|folder| vec![folder])
            } else {
                dialog.pick_files()
            };
            send(News::Picked(picked.unwrap_or_default()));
        });
    }

    /// The table, or the question for a folder if there is no table yet.
    fn folder_clicked(&mut self) {
        if self.folder.is_some() {
            self.show(Dialog::Folder);
        } else {
            self.pick(true);
        }
    }

    /// Asks where, and saves. `name` is without an extension.
    fn export(&mut self, reports: Vec<Arc<Report>>, name: String, format: Export) {
        let full = self.full;
        self.start(move |send| {
            let extension = match format {
                Export::Text => "txt",
                Export::Json => "json",
            };
            let dialog = rfd::FileDialog::new().set_file_name(format!("{name}.{extension}"));
            let Some(path) = dialog.save_file() else {
                return;
            };
            if let Err(error) =
                atomic_file::write(&path, exported(&reports, format, full).as_bytes())
            {
                send(News::Problem(format!(
                    "Cannot save {}: {error}",
                    path.display()
                )));
            }
        });
    }

    fn receive(&mut self) {
        let mut news = Vec::new();
        let mut crashed = false;
        self.jobs.retain(|job| {
            loop {
                match job.try_recv() {
                    Ok(News::End) => return false,
                    Ok(message) => news.push(message),
                    Err(TryRecvError::Empty) => return true,
                    Err(TryRecvError::Disconnected) => {
                        crashed = true;
                        return false;
                    }
                }
            }
        });
        if crashed {
            self.picking = false;
            self.problem = Some("Something went wrong inside mediarust.".to_owned());
        }
        for message in news {
            match message {
                News::Picked(paths) => {
                    self.picking = false;
                    self.add(paths);
                }
                News::One(path) => self.open(path, None),
                News::Many(paths) => self.read_folder(paths, false),
                News::Problem(problem) => self.problem = Some(problem),
                News::End => {}
            }
        }
        if let Some(file) = &mut self.file
            && file.receive(&self.ctx)
        {
            self.shown = None;
        }
        if let Some(folder) = &mut self.folder {
            folder.receive();
        }
    }

    /// The window is named after its file, to tell several apart.
    fn update_title(&mut self) {
        let title = match &self.file {
            Some(file) => format!("{} – mediarust", file_name(&file.path)),
            None => "mediarust".to_owned(),
        };
        if self.title != title {
            self.ctx
                .send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn copy(&self) {
        if let Some(report) = self.file.as_ref().and_then(File::report) {
            self.ctx.copy_text(output::text(report, self.full));
        }
    }

    fn keys(&mut self, ui: &Ui) {
        if self.problem.is_some() || self.dialog.is_some() {
            return;
        }
        let pressed = |shortcut| ui.input_mut(|i| i.consume_shortcut(shortcut));
        // First the one with Shift: the other would take it as well.
        if pressed(&OPEN_FOLDER) {
            self.folder_clicked();
        }
        if pressed(&OPEN) {
            self.pick(false);
        }
        if pressed(&COPY) {
            self.copy();
        }
        if pressed(&FIND) {
            ui.memory_mut(|m| m.request_focus(search_id()));
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F1)) {
            self.show(Dialog::About);
        }
        if self.escape(ui) {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
        // The other keys belong to whatever has the focus.
        if ui.memory(|m| m.focused().is_some()) {
            return;
        }
        // As in the table, and as the names are placed at the bottom.
        let keys = [
            [Key::ArrowLeft, Key::ArrowUp],
            [Key::ArrowRight, Key::ArrowDown],
        ];
        for (row, keys) in self.neighbours().into_iter().zip(keys) {
            let mut pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
            if let (Some(row), true) = (row, keys.into_iter().any(&mut pressed)) {
                self.open_from_folder(row);
                break;
            }
        }
    }

    /// Whether Escape was pressed and has nothing smaller to close than the window.
    fn escape(&self, ui: &Ui) -> bool {
        // egui has taken the focus away already, so `focused` is from the frame before.
        // A job can be an export that is not saved yet.
        if self.focused || egui::Popup::is_any_open(ui.ctx()) || !self.jobs.is_empty() {
            return false;
        }
        // Holding the key to close a dialog must not close the window as well.
        ui.input(|i| {
            i.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key { key: Key::Escape, pressed: true, repeat: false, modifiers, .. }
                        if modifiers.is_none()
                )
            })
        })
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        // The row starts as high as the buttons, so that all is centred in it.
        ui.spacing_mut().interact_size.y = 28.0;
        // Flat buttons keep their padding, so they need less space between them.
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding = [6.0, 4.0].into();
        let wide = ui.available_width() > 640.0;
        // The right side first: the rest gets the space that is left.
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let hint = "About mediarust, and its keys (F1)";
                if tool(ui, true, icon::QUESTION, "About", hint).clicked() {
                    self.show(Dialog::About);
                }
                if wide {
                    ui.weak(VERSION);
                }
                // The reading goes on when the table is closed.
                if let Some(progress) = self.folder.as_ref().and_then(Folder::progress) {
                    ui.spinner()
                        .on_hover_text(format!("Reading the folder: {progress}"));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    self.toolbar_left(ui);
                });
            });
        });
    }

    fn toolbar_left(&mut self, ui: &mut Ui) {
        let hint = format!("Open files ({})", ui.ctx().format_shortcut(&OPEN));
        if tool(ui, !self.picking, icon::FILE_PLUS, "Open files", &hint).clicked() {
            self.pick(false);
        }
        let keys = ui.ctx().format_shortcut(&OPEN_FOLDER);
        let (name, hint) = if self.folder.is_some() {
            (
                "Show folder",
                format!("Show the files of the folder ({keys})"),
            )
        } else {
            ("Open folder", format!("Open a folder ({keys})"))
        };
        let enabled = self.folder.is_some() || !self.picking;
        if tool(ui, enabled, icon::FOLDER_OPEN, name, &hint).clicked() {
            self.folder_clicked();
        }
        ui.separator();
        let report = self.file.as_ref().and_then(File::report).cloned();
        let hint = format!(
            "Copy everything about this file as text ({})",
            ui.ctx().format_shortcut(&COPY)
        );
        if tool(ui, report.is_some(), icon::COPY, "Copy", &hint).clicked() {
            self.copy();
        }
        ui.add_enabled_ui(report.is_some(), |ui| {
            let hint = "Save what is known about this file";
            if let Some(format) = export_menu(ui, flat(icon::EXPORT), hint)
                && let Some(report) = report
            {
                let name = file_name(&report.path);
                self.export(vec![report], name, format);
            }
        });
        ui.separator();
        for (view, icon, name, hint) in [
            (
                View::Summary,
                icon::INFO,
                "Summary",
                "Summary: the most important facts",
            ),
            (
                View::Tree,
                icon::TREE_VIEW,
                "Tree",
                "Tree: all facts, in groups",
            ),
            (
                View::Text,
                icon::TEXT_ALIGN_LEFT,
                "Text",
                "Text: all facts, as on the command line",
            ),
        ] {
            let chosen = self.view == view;
            if explain(ui.add(toggle(icon, chosen)), name, hint).clicked() {
                self.view = view;
            }
        }
        ui.separator();
        let enabled = self.view != View::Summary;
        let button = ui.add_enabled(enabled, toggle(icon::LIST_PLUS, self.full));
        let hint = "All details: also show the raw values";
        if explain(button, "All details", hint).clicked() {
            self.full = !self.full;
        }
        let edit = TextEdit::singleline(&mut self.search)
            .id(search_id())
            .hint_text(format!("{} Search", icon::MAGNIFYING_GLASS))
            .align(Align2::LEFT_CENTER)
            .desired_width((ui.available_width() - 12.0).clamp(40.0, 160.0));
        ui.add_enabled(enabled, edit).accessible_name("Search");
    }

    /// Below everything: the file before on the left, the one after on the right.
    fn neighbour_bar(&mut self, ui: &mut Ui) {
        let Some(folder) = &self.folder else { return };
        let mut open = None;
        ui.columns(2, |sides| {
            let layouts = [
                Layout::left_to_right(Align::Center),
                Layout::right_to_left(Align::Center),
            ];
            let parts = sides.iter_mut().zip(layouts).zip(self.neighbours());
            for (i, ((ui, layout), row)) in parts.enumerate() {
                let Some(row) = row else { continue };
                let file = &folder.rows[row];
                let name = file.name.as_str();
                let (button, what) = if i == 0 {
                    (Button::new((icon::CARET_LEFT, name)), "Previous file")
                } else {
                    (Button::new((name, icon::CARET_RIGHT)), "Next file")
                };
                ui.with_layout(layout, |ui| {
                    let button = ui.add(button.truncate().frame_when_inactive(false));
                    let hint = format!("{what}: {}", file.path.display());
                    if explain(button, what, &hint).clicked() {
                        open = Some(row);
                    }
                });
            }
        });
        if let Some(row) = open {
            self.open_from_folder(row);
        }
    }

    fn prepare(&mut self) {
        let Some(report) = self.file.as_ref().and_then(File::report) else {
            return;
        };
        let same = |s: &Shown| s.full == self.full && s.search == self.search;
        if self.shown.as_ref().is_some_and(same) {
            return;
        }
        let wanted = self.search.trim().to_lowercase();
        let fits = |text: &str| wanted.is_empty() || text.to_lowercase().contains(&wanted);
        let groups = report.titles().into_iter().zip(&report.streams);
        let groups = groups.map(|(title, stream)| {
            let mut lines = stream.lines(self.full);
            lines.retain(|line| fits(&line.label) || fits(&line.value));
            (title, lines)
        });
        let text = output::text(report, self.full);
        let text = if wanted.is_empty() {
            text
        } else {
            let lines = text.lines().filter(|line| fits(line));
            lines.collect::<Vec<_>>().join("\n")
        };
        self.shown = Some(Shown {
            full: self.full,
            search: self.search.clone(),
            cards: summary::cards(report),
            groups: groups.filter(|(_, lines)| !lines.is_empty()).collect(),
            text,
        });
    }

    fn details(&mut self, ui: &mut Ui) {
        self.prepare();
        let Some(file) = &self.file else {
            ui.centered_and_justified(|ui| {
                ui.label(if self.jobs.is_empty() || self.picking {
                    "Drop a media file or a folder here, or open one with the buttons above."
                } else {
                    "Reading…"
                });
            });
            return;
        };
        let place = self.folder.as_ref().zip(self.place);
        let place = place.and_then(|(folder, row)| folder.place(row));
        Sides::new().shrink_left().show(
            ui,
            |ui| {
                let name = RichText::new(file_name(&file.path)).heading();
                ui.add(Label::new(name).truncate())
                    .on_hover_text(file.path.to_string_lossy());
            },
            |ui| {
                if let Some(place) = place {
                    ui.weak(place);
                }
            },
        );
        ui.add_space(4.0);
        match &file.report {
            None => {
                ui.weak("Reading…");
                return;
            }
            Some(Err(problem)) => {
                ui.colored_label(ui.visuals().error_fg_color, problem);
                return;
            }
            Some(Ok(_)) => {}
        }
        let Some(shown) = &self.shown else { return };
        let empty = match self.view {
            View::Summary => false,
            View::Tree => shown.groups.is_empty(),
            View::Text => shown.text.is_empty(),
        };
        if empty {
            ui.label(format!("Nothing here contains “{}”.", self.search.trim()));
            return;
        }
        ScrollArea::both()
            .id_salt((&file.path, self.view as u8))
            .auto_shrink(false)
            .show(ui, |ui| match self.view {
                View::Summary => cards(ui, &shown.cards, file),
                View::Tree => tree(ui, &shown.groups),
                View::Text => {
                    // A `&str` can be selected and copied, but not changed.
                    let mut text = shown.text.as_str();
                    let edit = TextEdit::multiline(&mut text)
                        .font(TextStyle::Monospace)
                        .frame(Frame::NONE)
                        .desired_width(f32::INFINITY);
                    ui.add(edit).accessible_name("Report");
                }
            });
    }

    fn dropped(&mut self, ctx: &Context) {
        let (hovering, dropped) = ctx.input(|i| {
            let paths = i.raw.dropped_files.iter().map(|f| f.path().to_owned());
            (!i.raw.hovered_files.is_empty(), paths.collect::<Vec<_>>())
        });
        self.add(dropped);
        if hovering {
            let layer = LayerId::new(Order::Foreground, Id::unique("drop"));
            let (painter, area) = (ctx.layer_painter(layer), ctx.content_rect());
            painter.rect_filled(area, 0.0, Color32::from_black_alpha(180));
            let font = FontId::proportional(24.0);
            let text = "Drop to open";
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                text,
                font,
                Color32::WHITE,
            );
        }
    }

    fn show_problem(&mut self, ctx: &Context) {
        let Some(problem) = &self.problem else { return };
        let modal = Modal::new(Id::unique("problem")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading("That did not work");
            ui.label(problem);
            ui.add_space(8.0);
            let close = |ui: &mut Ui| ui.add(Button::new("Close").selected(true)).clicked();
            let (_, clicked) = Sides::new().show(ui, |_| {}, close);
            clicked || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
        });
        if modal.inner || modal.should_close() {
            self.problem = None;
        }
    }

    fn show_about(&mut self, ctx: &Context) {
        let modal = Modal::new(Id::unique("about")).show(ctx, |ui| {
            ui.set_max_width(380.0);
            ui.heading(format!("mediarust {VERSION}"));
            ui.label(
                "Shows technical details and tags of video, audio, subtitle and picture files.",
            );
            ui.hyperlink(env!("CARGO_PKG_REPOSITORY"));
            ui.label("MIT license. Parts come from MediaInfo, © MediaArea.net SARL, BSD-2-Clause license.");
            ui.add_space(8.0);
            Grid::new("keys")
                .num_columns(2)
                .spacing([16.0, 4.0])
                .min_row_height(0.0)
                .show(ui, |ui| {
                    for (keys, what) in [
                        (ctx.format_shortcut(&OPEN).as_str(), "Open files"),
                        (
                            &ctx.format_shortcut(&OPEN_FOLDER),
                            "Open a folder, or go back to it",
                        ),
                        (&ctx.format_shortcut(&FIND), "Search (Tree and Text)"),
                        (&ctx.format_shortcut(&COPY), "Copy the report as text"),
                        ("Arrow keys", "Previous or next file of the folder"),
                        ("F1", "Show this"),
                        ("Escape", "Close the dialog, or mediarust"),
                    ] {
                        ui.strong(keys);
                        ui.label(what);
                        ui.end_row();
                    }
                });
            ui.add_space(8.0);
            let close = |ui: &mut Ui| ui.add(Button::new("Close").selected(true)).clicked();
            let (_, clicked) = Sides::new().show(ui, |_| {}, close);
            // With the focus on the link, Enter opens that.
            let free = ui.memory(|m| m.focused().is_none());
            clicked || free && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
        });
        if modal.inner || modal.should_close() {
            self.dialog = None;
        }
    }

    fn show_folder(&mut self, ctx: &Context) {
        let Some(folder) = &mut self.folder else {
            self.dialog = None;
            return;
        };
        match folder.dialog(ctx, !self.picking) {
            None => {}
            Some(Action::Pick) => self.pick(true),
            Some(Action::Deep(deep)) => {
                let paths = folder.paths.clone();
                self.read_folder(paths, deep);
            }
            Some(Action::Open(row)) => self.open_from_folder(row),
            Some(Action::Export(format)) => {
                let reports = folder.reports();
                self.export(reports, "media".to_owned(), format);
            }
            Some(Action::Close) => self.dialog = None,
        }
    }
}

impl eframe::App for App {
    /// Also called while the window is hidden. Nothing may be drawn here.
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.receive();
        self.update_title();
        if let Some(system) = &self.system {
            ctx.set_theme(system.theme().unwrap_or(egui::Theme::Light));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.keys(ui);
        Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        if self.neighbours() != [None, None] {
            Panel::bottom("neighbours").show(ui, |ui| self.neighbour_bar(ui));
        }
        CentralPanel::default().show(ui, |ui| self.details(ui));
        let ctx = ui.ctx().clone();
        self.dropped(&ctx);
        // One dialog at a time, problems first.
        match self.dialog {
            _ if self.problem.is_some() => self.show_problem(&ctx),
            Some(Dialog::About) => self.show_about(&ctx),
            Some(Dialog::Folder) => self.show_folder(&ctx),
            None => {}
        }
        self.focused = ctx.memory(|m| m.focused().is_some());
    }
}

/// A toolbar button without a frame until the mouse is over it.
fn flat(icon: &str) -> Button<'_> {
    Button::new(RichText::new(icon).size(20.0)).frame_when_inactive(false)
}

/// A toolbar button that shows whether it is on.
fn toggle(icon: &str, on: bool) -> Button<'_> {
    flat(icon).selected(on).frame_when_inactive(on)
}

/// An icon says nothing to a screen reader, and not always enough to others.
fn explain(button: Response, name: &str, hint: &str) -> Response {
    button
        .accessible_name(name)
        .on_hover_text(hint)
        .on_disabled_hover_text(hint)
}

fn tool(ui: &mut Ui, enabled: bool, icon: &str, name: &str, hint: &str) -> Response {
    explain(ui.add_enabled(enabled, flat(icon)), name, hint)
}

fn export_menu(ui: &mut Ui, button: Button<'_>, hint: &str) -> Option<Export> {
    let menu = egui::containers::menu::MenuButton::from_button(button);
    let (button, chosen) = menu.ui(ui, |ui| {
        let text = ui.button("As text…").clicked().then_some(Export::Text);
        let json = ui.button("As JSON…").clicked().then_some(Export::Json);
        text.or(json)
    });
    explain(button, "Export", hint);
    chosen.and_then(|menu| menu.inner)
}

fn search_id() -> Id {
    Id::unique("search")
}

fn exported(reports: &[Arc<Report>], format: Export, full: bool) -> String {
    match format {
        Export::Text => {
            let texts = reports.iter().map(|r| output::text(r, full));
            texts.collect::<Vec<_>>().join("\n")
        }
        Export::Json => output::json(reports.iter().map(AsRef::as_ref)),
    }
}

fn cards(ui: &mut Ui, cards: &[Card], file: &File) {
    let size = [jobs::COVER as f32; 2];
    // Keeps its place free, or the text would jump with each file.
    let coming = file.loading.is_some() && file.report().is_some_and(|r| r.general().has("Cover"));
    for (at, card) in cards.iter().enumerate() {
        Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                if let Some(cover) = file.cover.as_ref().filter(|_| at == 0) {
                    let picture = egui::Image::new(cover).alt_text("Cover");
                    ui.add(picture.max_size(size.into()));
                } else if coming && at == 0 {
                    ui.allocate_space(size.into());
                }
                ui.vertical(|ui| {
                    ui.strong(&card.title);
                    if !card.headline.is_empty() {
                        ui.add(Label::new(&card.headline).wrap());
                    }
                    rows(ui, at, card.rows.iter().map(|(a, b)| (a, b)));
                });
            });
        });
    }
}

fn tree(ui: &mut Ui, groups: &[(String, Vec<Line>)]) {
    for (title, lines) in groups {
        CollapsingHeader::new(RichText::new(title).strong())
            .default_open(true)
            .show(ui, |ui| {
                rows(ui, title, lines.iter().map(|l| (&l.label, &l.value)));
            });
    }
}

fn rows<'a>(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    rows: impl Iterator<Item = (&'a String, &'a String)>,
) {
    Grid::new(id)
        .num_columns(2)
        .spacing([16.0, 4.0])
        .min_row_height(0.0)
        .show(ui, |ui| {
            for (label, value) in rows {
                ui.add(Label::new(RichText::new(label).weak()).extend());
                // Long ones, such as the settings of x264, would make the window very wide.
                ui.scope(|ui| {
                    ui.set_max_width(
                        (ui.ctx().content_rect().right() - ui.cursor().left() - 40.0).max(200.0),
                    );
                    ui.add(Label::new(value).wrap());
                });
                ui.end_row();
            }
        });
}
