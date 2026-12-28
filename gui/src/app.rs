//! What the window shows. Slow work happens on other threads, see `jobs`.

use crate::jobs::{self, Analysed};
use crate::summary::{self, Card};
use crate::{atomic_file, theme};
use eframe::egui::{
    self, Align2, Button, CentralPanel, CollapsingHeader, Color32, Context, FontDefinitions,
    FontId, Frame, Grid, Id, Key, KeyboardShortcut, Label, LayerId, Modal, Modifiers, Order, Panel,
    Response, RichText, ScrollArea, Sides, TextEdit, TextStyle, TextureHandle, TextureOptions, Ui,
};
use egui_phosphor::regular as icon;
use mediarust_core::{Line, Report, output};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

#[cfg(test)]
mod tests;

const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const FIND: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::F);
const COPY: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::C);

const NAME: &str = concat!("mediarust ", env!("CARGO_PKG_VERSION"));

/// What background jobs send.
enum News {
    Picked(Vec<PathBuf>),
    Analysed(Box<Analysed>),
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

struct Item {
    id: u64,
    path: PathBuf,
    name: String,
    report: Result<Arc<Report>, String>,
    cover: Option<TextureHandle>,
}

/// The selected file, prepared for drawing. Made again only when one of the first
/// fields is different.
struct Shown {
    id: u64,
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
    /// Tells the threads that nobody waits for their files any more.
    cancelled: Arc<AtomicBool>,
    items: Vec<Item>,
    next_id: u64,
    selected: Option<u64>,
    view: View,
    full: bool,
    search: String,
    shown: Option<Shown>,
    problem: Option<String>,
    about: bool,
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
            cancelled: Arc::default(),
            items: Vec::new(),
            next_id: 0,
            selected: None,
            view: View::Summary,
            full: false,
            search: String::new(),
            shown: None,
            problem: None,
            about: false,
        };
        app.analyse(paths);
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

    fn analyse(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let cancelled = self.cancelled.clone();
        self.start(move |send| {
            jobs::analyse(&paths, &cancelled, |found| {
                send(News::Analysed(Box::new(found)));
            });
        });
    }

    fn pick(&mut self, folder: bool) {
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

    fn export(&mut self, format: Export) {
        let reports = self.items.iter().filter_map(|i| i.report.clone().ok());
        let reports: Vec<Arc<Report>> = reports.collect();
        let full = self.full;
        self.start(move |send| {
            let name = match format {
                Export::Text => "media.txt",
                Export::Json => "media.json",
            };
            let Some(path) = rfd::FileDialog::new().set_file_name(name).save_file() else {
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
            self.problem = Some("Something went wrong inside mediarust.".to_owned());
        }
        for message in news {
            match message {
                News::Picked(paths) => self.analyse(paths),
                News::Analysed(found) => self.add(*found),
                News::Problem(problem) => self.problem = Some(problem),
                News::End => {}
            }
        }
    }

    fn add(&mut self, found: Analysed) {
        self.next_id += 1;
        let id = self.next_id;
        let name = found.path.file_name().unwrap_or(found.path.as_os_str());
        let cover = found.cover.map(|picture| {
            let options = TextureOptions::LINEAR;
            self.ctx
                .load_texture(format!("cover {id}"), picture, options)
        });
        let item = Item {
            id,
            name: name.to_string_lossy().into_owned(),
            path: found.path,
            report: found.report.map(Arc::new),
            cover,
        };
        // A file that is opened again is read again, but stays where it is.
        match self.items.iter_mut().find(|old| old.path == item.path) {
            Some(old) => {
                if self.selected == Some(old.id) {
                    self.selected = Some(id);
                }
                *old = item;
            }
            None => self.items.push(item),
        }
        self.selected.get_or_insert(id);
    }

    fn position(&self) -> Option<usize> {
        self.items.iter().position(|i| Some(i.id) == self.selected)
    }

    fn remove_selected(&mut self) {
        let Some(at) = self.position() else { return };
        self.items.remove(at);
        let next = self.items.get(at).or(self.items.last());
        self.selected = next.map(|item| item.id);
    }

    fn clear(&mut self) {
        // Files that are still being read must not come back.
        self.cancelled.store(true, Relaxed);
        self.cancelled = Arc::default();
        self.jobs.clear();
        self.items.clear();
        self.selected = None;
    }

    fn copy(&self) {
        if let Some(Ok(report)) = self.position().map(|at| &self.items[at].report) {
            self.ctx.copy_text(output::text(report, self.full));
        }
    }

    fn keys(&mut self, ui: &Ui) {
        if self.problem.is_some() || self.about {
            return;
        }
        let pressed = |shortcut| ui.input_mut(|i| i.consume_shortcut(shortcut));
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
            self.about = true;
        }
        // The other keys belong to whatever has the focus.
        if ui.memory(|m| m.focused().is_some()) {
            return;
        }
        let key = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        if key(Key::Delete) {
            self.remove_selected();
        }
        let step = i32::from(key(Key::ArrowDown)) - i32::from(key(Key::ArrowUp));
        if let Some(at) = self.position().filter(|_| step != 0) {
            let next = at.saturating_add_signed(step as isize);
            if let Some(item) = self.items.get(next) {
                self.selected = Some(item.id);
            }
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        let any = self.items.iter().any(|i| i.report.is_ok());
        let current = self
            .position()
            .is_some_and(|at| self.items[at].report.is_ok());
        let busy = !self.jobs.is_empty();
        ui.horizontal_wrapped(|ui| {
            // Flat buttons keep their padding, so they need less space between them.
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().button_padding = [6.0, 4.0].into();
            let hint = format!("Open files ({})", ui.ctx().format_shortcut(&OPEN));
            if tool(ui, true, icon::FILE_PLUS, "Open files", &hint).clicked() {
                self.pick(false);
            }
            let hint = "Open a folder";
            if tool(ui, true, icon::FOLDER_OPEN, "Open folder", hint).clicked() {
                self.pick(true);
            }
            ui.separator();
            let hint = format!(
                "Copy everything about this file as text ({})",
                ui.ctx().format_shortcut(&COPY)
            );
            if tool(ui, current, icon::COPY, "Copy", &hint).clicked() {
                self.copy();
            }
            ui.add_enabled_ui(any, |ui| {
                let button = flat(icon::EXPORT);
                let menu = egui::containers::menu::MenuButton::from_button(button);
                let (button, _) = menu.ui(ui, |ui| {
                    if ui.button("All files as text…").clicked() {
                        self.export(Export::Text);
                    }
                    if ui.button("All files as JSON…").clicked() {
                        self.export(Export::Json);
                    }
                });
                explain(button, "Export", "Save what is known about all files");
            });
            let enabled = busy || !self.items.is_empty();
            let hint = "Clear the list. The files stay on the disk.";
            if tool(ui, enabled, icon::BROOM, "Clear", hint).clicked() {
                self.clear();
            }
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
                .desired_width(160.0);
            ui.add_enabled(enabled, edit).accessible_name("Search");
            let hint = "About mediarust, and its keys (F1)";
            if tool(ui, true, icon::QUESTION, "About", hint).clicked() {
                self.about = true;
            }
            if busy {
                ui.spinner();
            }
        });
    }

    fn list(&mut self, ui: &mut Ui) {
        let height = ui.spacing().interact_size.y;
        let mut remove = false;
        ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            height,
            self.items.len(),
            |ui, rows| {
                for item in &self.items[rows] {
                    ui.push_id(item.id, |ui| {
                        let mut text = RichText::new(&item.name);
                        if item.report.is_err() {
                            text = text.color(ui.visuals().error_fg_color);
                        }
                        let selected = Some(item.id) == self.selected;
                        let button = Button::new(text)
                            .selected(selected)
                            .frame_when_inactive(selected)
                            .truncate()
                            .min_size([ui.available_width(), height].into());
                        let row = ui.add(button).on_hover_text(item.path.to_string_lossy());
                        if row.clicked() || row.secondary_clicked() {
                            self.selected = Some(item.id);
                            // The arrow keys go on from here, not through the buttons.
                            row.surrender_focus();
                        }
                        row.context_menu(|ui| {
                            if ui.button("Copy path").clicked() {
                                ui.copy_text(item.path.to_string_lossy().into_owned());
                            }
                            remove = ui.button("Remove from list").clicked();
                        });
                    });
                }
            },
        );
        if remove {
            self.remove_selected();
        }
    }

    fn prepare(&mut self) {
        let Some(item) = self.position().map(|at| &self.items[at]) else {
            self.shown = None;
            return;
        };
        let Ok(report) = &item.report else { return };
        let same = |s: &Shown| s.id == item.id && s.full == self.full && s.search == self.search;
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
            id: item.id,
            full: self.full,
            search: self.search.clone(),
            cards: summary::cards(report),
            groups: groups.filter(|(_, lines)| !lines.is_empty()).collect(),
            text,
        });
    }

    fn details(&mut self, ui: &mut Ui) {
        self.prepare();
        let Some(item) = self.position().map(|at| &self.items[at]) else {
            ui.centered_and_justified(|ui| {
                ui.label(if self.jobs.is_empty() {
                    "Drop media files or folders here, or open them with the buttons above."
                } else {
                    "Reading…"
                });
            });
            return;
        };
        if let Err(problem) = &item.report {
            ui.colored_label(ui.visuals().error_fg_color, problem);
            return;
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
            .id_salt((item.id, self.view as u8))
            .auto_shrink(false)
            .show(ui, |ui| match self.view {
                View::Summary => cards(ui, &shown.cards, item.cover.as_ref()),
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
        self.analyse(dropped);
        if hovering {
            let layer = LayerId::new(Order::Foreground, Id::unique("drop"));
            let (painter, area) = (ctx.layer_painter(layer), ctx.content_rect());
            painter.rect_filled(area, 0.0, Color32::from_black_alpha(180));
            let font = FontId::proportional(24.0);
            let text = "Drop to add these files";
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
            ui.heading(NAME);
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
                        (&ctx.format_shortcut(&FIND), "Search (Tree and Text)"),
                        (&ctx.format_shortcut(&COPY), "Copy the report as text"),
                        ("Up, Down", "Previous or next file"),
                        ("Delete", "Remove the file from the list"),
                        ("F1", "Show this"),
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
            self.about = false;
        }
    }
}

impl eframe::App for App {
    /// Also called while the window is hidden. Nothing may be drawn here.
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.receive();
        if let Some(system) = &self.system {
            ctx.set_theme(system.theme().unwrap_or(egui::Theme::Light));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.keys(ui);
        Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        Panel::bottom("version").show(ui, |ui| {
            let text = RichText::new(NAME).small().weak();
            Sides::new().show(ui, |_| {}, |ui| ui.label(text));
        });
        if !self.items.is_empty() {
            Panel::left("files")
                .resizable(true)
                .default_size(220.0)
                .show(ui, |ui| self.list(ui));
        }
        CentralPanel::default().show(ui, |ui| self.details(ui));
        let ctx = ui.ctx().clone();
        self.dropped(&ctx);
        // One dialog at a time, problems first.
        if self.problem.is_some() {
            self.show_problem(&ctx);
        } else if self.about {
            self.show_about(&ctx);
        }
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

fn cards(ui: &mut Ui, cards: &[Card], cover: Option<&TextureHandle>) {
    for (at, card) in cards.iter().enumerate() {
        Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                if let Some(cover) = cover.filter(|_| at == 0) {
                    let picture = egui::Image::new(cover).alt_text("Cover");
                    ui.add(picture.max_size([jobs::COVER as f32; 2].into()));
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
