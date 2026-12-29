//! The dialog for a whole folder: a table with the basic facts of each file.

use super::{Export, export_menu, file_name};
use crate::jobs::{self, Outcome};
use crate::summary::{self, Cell};
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, Button, Context, Id, Key, Label, Layout, Modal, Modifiers, ProgressBar, RichText,
    ScrollArea, Sense, Sides, Stroke, TextFormat, TextStyle, Ui, vec2,
};
use egui_extras::{Column, TableBuilder};
use mediarust_core::Report;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

/// Widths of `summary::COLUMNS`. The name gets the rest.
const WIDTHS: [f32; summary::COLUMNS.len()] = [96.0, 160.0, 156.0, 76.0, 62.0, 72.0];
/// In a smaller window the table scrolls sideways.
const NARROWEST: f32 = 830.0;

pub(super) struct Row {
    pub(super) path: PathBuf,
    pub(super) name: String,
    /// The folder below the one that was opened.
    inside: String,
    pub(super) report: Outcome,
    cells: [Cell; summary::COLUMNS.len()],
}

impl Row {
    fn new(path: &Path, report: Outcome, folders: &[PathBuf]) -> Self {
        let inside = folders.iter().find_map(|f| path.strip_prefix(f).ok());
        let inside = inside.and_then(Path::parent).unwrap_or(Path::new(""));
        Self {
            path: path.to_owned(),
            name: file_name(path),
            inside: inside.to_string_lossy().into_owned(),
            cells: report
                .as_ref()
                .map_or_else(|_| Default::default(), |r| summary::cells(r)),
            report,
        }
    }
}

enum News {
    Found(usize),
    Read(Box<Row>),
    Other,
    Problem(String),
}

/// Reading in progress. Dropping it stops the thread.
struct Scan {
    news: Receiver<News>,
    cancelled: Arc<AtomicBool>,
}

impl Scan {
    fn start(ctx: &Context, paths: Vec<PathBuf>, deep: bool) -> Self {
        let (sender, news) = channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let (ctx, stop) = (ctx.clone(), cancelled.clone());
        std::thread::spawn(move || {
            jobs::scan(&paths, deep, &stop, |event| {
                let _ = sender.send(match event {
                    jobs::Event::Found(count) => News::Found(count),
                    jobs::Event::Read(path, report) => {
                        News::Read(Box::new(Row::new(path, report, &paths)))
                    }
                    jobs::Event::Other => News::Other,
                    jobs::Event::Problem(problem) => News::Problem(problem),
                });
                // Not for each file: there can be thousands.
                ctx.request_repaint_after(Duration::from_millis(60));
            });
            drop(sender);
            ctx.request_repaint();
        });
        Self { news, cancelled }
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancelled.store(true, Relaxed);
    }
}

/// The files of a folder. They stay while the dialog is closed, and the reading goes on.
pub(super) struct Folder {
    /// The path, or how many files it is.
    title: String,
    pub(super) paths: Vec<PathBuf>,
    /// Whether the folders inside are read as well. Not at first: it may be a whole disk.
    deep: bool,
    /// In the order they were read. New ones come at the end, so numbers stay valid.
    pub(super) rows: Vec<Row>,
    /// Row numbers as shown.
    order: Vec<usize>,
    /// The column, and whether it is ascending. Column 0 is the name.
    sort: (usize, bool),
    pub(super) selected: Option<usize>,
    scroll_to_selected: bool,
    scan: Option<Scan>,
    /// How many files there are to read. `None` while they are being looked for.
    total: Option<usize>,
    /// Files that are neither video nor audio.
    others: usize,
    message: Option<String>,
}

/// What the user wants from the dialog.
pub(super) enum Action {
    Pick,
    /// With the folders inside, or without.
    Deep(bool),
    /// The number of the row.
    Open(usize),
    Export(Export),
    Close,
}

impl Folder {
    pub(super) fn new(ctx: &Context, paths: Vec<PathBuf>, deep: bool) -> Self {
        let title = match paths.as_slice() {
            [path] => path.display().to_string(),
            _ => format!("{} files or folders", paths.len()),
        };
        Self {
            title,
            paths: paths.clone(),
            deep,
            rows: Vec::new(),
            order: Vec::new(),
            sort: (0, true),
            selected: None,
            scroll_to_selected: false,
            scan: Some(Scan::start(ctx, paths, deep)),
            total: None,
            others: 0,
            message: None,
        }
    }

    pub(super) fn receive(&mut self) {
        let mut changed = false;
        while let Some(scan) = &self.scan {
            match scan.news.try_recv() {
                Ok(News::Found(count)) => self.total = Some(count),
                Ok(News::Read(row)) => {
                    self.rows.push(*row);
                    changed = true;
                }
                Ok(News::Other) => self.others += 1,
                Ok(News::Problem(problem)) => self.message = Some(problem),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.scan = None,
            }
        }
        if changed {
            self.sort_rows();
            // So that Enter and the arrow keys work at once.
            self.selected = self.selected.or(self.order.first().copied());
        }
    }

    /// "12 of 60", or `None` when all is done.
    pub(super) fn progress(&self) -> Option<String> {
        self.scan.as_ref()?;
        Some(match self.total {
            Some(total) => format!("{} of {total}", self.rows.len() + self.others),
            None => "looking for files…".to_owned(),
        })
    }

    pub(super) fn reports(&self) -> Vec<Arc<Report>> {
        let rows = self.order.iter().map(|&row| &self.rows[row]);
        rows.filter_map(|row| row.report.clone().ok()).collect()
    }

    fn position(&self, row: usize) -> Option<usize> {
        self.order.iter().position(|&r| r == row)
    }

    /// "3 of 20"
    pub(super) fn place(&self, row: usize) -> Option<String> {
        let at = self.position(row)?;
        Some(format!("{} of {}", at + 1, self.order.len()))
    }

    /// The files before and after this one in the table.
    pub(super) fn neighbours(&self, row: usize) -> [Option<usize>; 2] {
        let Some(at) = self.position(row) else {
            return [None, None];
        };
        let before = at.checked_sub(1).map(|at| self.order[at]);
        [before, self.order.get(at + 1).copied()]
    }

    /// Selects the row, also for the next time the dialog opens.
    pub(super) fn go_to(&mut self, row: usize) {
        self.selected = Some(row);
        self.scroll_to_selected = true;
    }

    fn sort_rows(&mut self) {
        let (column, ascending) = self.sort;
        let rows = &self.rows;
        self.order = (0..rows.len()).collect();
        self.order.sort_by(|&a, &b| {
            let order = match column.checked_sub(1) {
                // Files are read in the order of their names, folder by folder.
                None if ascending => a.cmp(&b),
                None => b.cmp(&a),
                Some(cell) => compare(&rows[a].cells[cell], &rows[b].cells[cell], ascending),
            };
            order.then(a.cmp(&b))
        });
    }

    fn move_selection(&mut self, step: isize) {
        let now = self.selected.and_then(|row| self.position(row));
        let next = now.map_or(0, |at| at.saturating_add_signed(step));
        let last = self.order.len().saturating_sub(1);
        if let Some(&row) = self.order.get(next.min(last)) {
            self.go_to(row);
        }
    }

    /// Whether Enter was pressed. The keys work on the table, as nothing else needs them.
    fn keys(&mut self, ui: &Ui) -> bool {
        // In the menu they belong to that, and on a button Enter presses it.
        if egui::Popup::is_any_open(ui.ctx()) || ui.memory(|m| m.focused().is_some()) {
            return false;
        }
        let end = isize::MAX;
        for (key, step) in [
            (Key::ArrowDown, 1),
            (Key::ArrowUp, -1),
            (Key::PageDown, 15),
            (Key::PageUp, -15),
            (Key::End, end),
            (Key::Home, -end),
        ] {
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                self.move_selection(step);
            }
        }
        ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
    }

    /// Returns whether a row was clicked twice.
    fn table(&mut self, ui: &mut Ui) -> bool {
        let mut clicked = None;
        let mut opened = false;
        let mut sort = None;
        let height = ui.text_style_height(&TextStyle::Body) + 6.0;
        let mut table = TableBuilder::new(ui)
            .striped(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .auto_shrink(false)
            // Or it would be higher than a small window.
            .min_scrolled_height(0.0)
            .column(Column::remainder().at_least(80.0).clip(true));
        for width in WIDTHS {
            table = table.column(Column::exact(width).clip(true));
        }
        if std::mem::take(&mut self.scroll_to_selected)
            && let Some(at) = self.selected.and_then(|row| self.position(row))
        {
            table = table.scroll_to_row(at, None);
        }
        let titles = std::iter::once("File").chain(summary::COLUMNS);
        table
            .header(height + 4.0, |mut header| {
                for (i, title) in titles.enumerate() {
                    header.col(|ui| {
                        let text = RichText::new(title).strong();
                        let button = ui.add(Button::new(text).frame_when_inactive(false));
                        if self.sort.0 == i {
                            sort_arrow(ui, button.rect.right_center(), self.sort.1);
                        }
                        if button.clicked() {
                            button.surrender_focus();
                            sort = Some(i);
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(height, self.order.len(), |mut line| {
                    let index = self.order[line.index()];
                    let row = &self.rows[index];
                    line.set_selected(self.selected == Some(index));
                    line.col(|ui| name(ui, row));
                    for cell in &row.cells {
                        line.col(|ui| {
                            ui.add(Label::new(&cell.text).truncate().selectable(false));
                        });
                    }
                    if line.response().clicked() {
                        clicked = Some(index);
                    }
                    opened |= line.response().double_clicked();
                });
            });
        if let Some(column) = sort {
            self.sort = (column, self.sort.0 != column || !self.sort.1);
            self.sort_rows();
        }
        if clicked.is_some() {
            self.selected = clicked;
        }
        opened
    }

    fn status(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.set_min_height(22.0);
            if let Some(progress) = self.progress() {
                let done = (self.rows.len() + self.others) as f32;
                let part = done / self.total.unwrap_or(1).max(1) as f32;
                let bar = ProgressBar::new(part).desired_height(18.0).text(progress);
                ui.add(bar.desired_width(180.0));
                if ui.button("Stop").clicked() {
                    self.scan = None;
                    self.message = Some("Stopped before the end.".to_owned());
                }
            } else {
                ui.label(match self.rows.len() {
                    0 if self.deep => "No video or audio files found.".to_owned(),
                    0 => {
                        "No video or audio files found. There may be some in subfolders.".to_owned()
                    }
                    1 => "1 file".to_owned(),
                    count => format!("{count} files"),
                });
                if self.others > 0 {
                    ui.weak(format!("{} other files not shown", self.others));
                }
            }
            if let Some(message) = &self.message {
                let text = RichText::new(message).color(ui.visuals().warn_fg_color);
                ui.add(Label::new(text).truncate());
            }
        });
    }

    fn contents(&mut self, ui: &mut Ui, height: f32) -> Option<Action> {
        self.status(ui);
        let enter = self.keys(ui);
        let size = vec2(ui.available_width(), height);
        let twice = ui.allocate_ui(size, |ui| {
            ui.set_min_size(size);
            let area = ScrollArea::horizontal().auto_shrink(false);
            let area = area.show(ui, |ui| {
                ui.set_width(size.x.max(NARROWEST));
                self.table(ui)
            });
            area.inner
        });
        // The whole path, or what is wrong with the selected one.
        let selected = self.selected.map(|row| &self.rows[row]);
        let line = match selected.map(|row| (&row.report, &row.path)) {
            Some((Err(problem), _)) => RichText::new(problem).color(ui.visuals().error_fg_color),
            Some((_, path)) => RichText::new(path.to_string_lossy()).weak(),
            None => RichText::new(""),
        };
        ui.add(Label::new(line).truncate());
        let any = self.rows.iter().any(|row| row.report.is_ok());
        let (export, (open, close)) = Sides::new().show(
            ui,
            |ui| {
                ui.add_enabled_ui(any, |ui| {
                    let hint = "Save what is known about all these files";
                    export_menu(ui, Button::new("Export"), hint)
                })
                .inner
            },
            |ui| {
                let ready = self.selected.is_some();
                let open = ui.add_enabled(ready, Button::new("Open").selected(ready));
                (open.clicked(), ui.button("Close").clicked())
            },
        );
        if let (Some(row), true) = (self.selected, open || enter || twice.inner) {
            return Some(Action::Open(row));
        }
        let close = close.then_some(Action::Close);
        export.map(Action::Export).or(close)
    }

    pub(super) fn dialog(&mut self, ctx: &Context, can_pick: bool) -> Option<Action> {
        let screen = ctx.content_rect().size();
        let modal = Modal::new(Id::unique("folder")).show(ctx, |ui| {
            ui.set_width((screen.x - 36.0).min(1100.0));
            let top = ui.horizontal(|ui| {
                let button = Button::new("Select folder…").min_size(vec2(120.0, 26.0));
                let pick = ui.add_enabled(can_pick, button).clicked();
                let mut deep = self.deep;
                let changed = ui.checkbox(&mut deep, "Include subfolders").changed();
                ui.add(Label::new(RichText::new(&self.title).strong()).truncate());
                let pick = pick.then_some(Action::Pick);
                pick.or(changed.then_some(Action::Deep(deep)))
            });
            // What is above and below the table needs about 180.
            let action = self.contents(ui, (screen.y - 180.0).clamp(80.0, 640.0));
            top.inner.or(action)
        });
        let close = modal.should_close();
        modal.inner.or(close.then_some(Action::Close))
    }
}

/// The name, and after it the folder: that is the part to cut off if it is too long.
fn name(ui: &mut Ui, row: &Row) {
    let visuals = ui.visuals();
    let color = match row.report {
        Ok(_) => visuals.text_color(),
        Err(_) => visuals.error_fg_color,
    };
    let font = TextStyle::Body.resolve(ui.style());
    let mut text = LayoutJob::default();
    text.append(&row.name, 0.0, TextFormat::simple(font.clone(), color));
    if !row.inside.is_empty() {
        let weak = TextFormat::simple(font, visuals.weak_text_color());
        text.append(&row.inside, 10.0, weak);
    }
    ui.add(Label::new(text).truncate().selectable(false))
        .on_hover_text(row.path.to_string_lossy());
}

/// Files without a value come last in both directions.
pub(super) fn compare(a: &Cell, b: &Cell, ascending: bool) -> Ordering {
    let missing = |cell: &Cell| (cell.text.is_empty(), cell.number.is_none());
    let missing = missing(a).cmp(&missing(b));
    let order = match (a.number, b.number) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        _ => a.text.cmp(&b.text),
    };
    missing.then(if ascending { order } else { order.reverse() })
}

/// Drawn, because the fonts of egui have no such character.
fn sort_arrow(ui: &Ui, at: egui::Pos2, up: bool) {
    let (center, tip) = (at + vec2(5.0, 0.0), if up { -3.0 } else { 3.0 });
    let points = vec![
        center + vec2(-4.0, -tip),
        center + vec2(4.0, -tip),
        center + vec2(0.0, tip),
    ];
    let color = ui.visuals().text_color();
    ui.painter()
        .add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
}
