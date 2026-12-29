//! Uses the window like a person would. No display is needed.

use super::*;
use eframe::App as _;
use eframe::egui::Event;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The app in a test window. It is there from the first frame on.
///
/// `build_eframe` of `egui_kittest` would do the same, but it turns accesskit on, and that
/// brings in zbus 5.
struct TestApp(Option<App>);

impl std::ops::Deref for TestApp {
    type Target = App;
    fn deref(&self) -> &App {
        self.0.as_ref().unwrap()
    }
}

impl std::ops::DerefMut for TestApp {
    fn deref_mut(&mut self) -> &mut App {
        self.0.as_mut().unwrap()
    }
}

type Window = Harness<'static, TestApp>;

fn start(paths: Vec<PathBuf>) -> Window {
    let made = Rc::new(RefCell::new(None));
    let new = made.clone();
    let mut frame = eframe::Frame::_new_kittest();
    let mut window = Harness::builder()
        .with_size([900.0, 600.0])
        .with_context_setup(move |ctx| *new.borrow_mut() = Some(App::new(ctx, paths)))
        .build_ui_state(
            move |ui, app: &mut TestApp| {
                let app = app.0.get_or_insert_with(|| made.take().unwrap());
                app.logic(ui, &mut frame);
                // The whole window, as in the real one: `ui` has a margin.
                let window = egui::UiBuilder::new().max_rect(ui.ctx().viewport_rect());
                let mut root = Ui::new(ui.ctx().clone(), Id::unique("window"), window);
                app.ui(&mut root, &mut frame);
            },
            TestApp(None),
        );
    wait_until(&mut window, "ready", idle);
    window
}

/// Nothing is being read.
fn idle(app: &App) -> bool {
    let file = app.file.as_ref().is_none_or(|file| file.loading.is_none());
    let folder = app.folder.as_ref().is_none_or(|f| f.progress().is_none());
    app.jobs.is_empty() && file && folder
}

/// Waits for background work, however slow the machine is.
fn wait_until(window: &mut Window, what: &str, ready: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready(window.state()) {
        assert!(Instant::now() < deadline, "never {what}");
        std::thread::sleep(Duration::from_millis(5));
        window.step();
    }
    // Let the layout settle, so that clicks land where things are.
    window.run_steps(3);
}

fn click(window: &mut Window, label: &str) {
    window.get_by_label(label).click();
    window.run_steps(3);
}

/// One second of silence.
fn wav(folder: &Path, name: &str) -> PathBuf {
    let mut bytes = b"RIFF\x24\x77\x01\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    bytes.extend(48_000u32.to_le_bytes());
    bytes.extend(96_000u32.to_le_bytes());
    bytes.extend(b"\x02\0\x10\0data\0\x77\x01\0");
    bytes.resize(44 + 96_000, 0);
    let path = folder.join(name);
    fs::write(&path, bytes).unwrap();
    path
}

/// A folder with a file for each name.
fn folder(names: &[&str]) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    for name in names {
        fs::create_dir_all(folder.path().join(name).parent().unwrap()).unwrap();
        wav(folder.path(), name);
    }
    folder
}

fn press(window: &mut Window, key: Key) {
    window.key_press(key);
    window.run_steps(3);
}

/// The file on the screen.
fn shown(window: &Window) -> Option<String> {
    let file = window.state().file.as_ref();
    file.map(|file| file_name(&file.path))
}

fn in_table(window: &Window) -> bool {
    matches!(window.state().dialog, Some(Dialog::Folder))
}

/// The names in the table, from top to bottom.
fn listed(window: &Window) -> Vec<&str> {
    let folder = window.state().folder.as_ref().unwrap();
    let mut names = Vec::new();
    let mut next = (0..folder.rows.len()).find(|&row| folder.neighbours(row)[0].is_none());
    while let Some(row) = next {
        names.push(folder.rows[row].name.as_str());
        next = folder.neighbours(row)[1];
    }
    names
}

#[test]
fn shows_a_summary_the_tree_and_the_text() {
    let folder = tempfile::tempdir().unwrap();
    let mut window = start(vec![wav(folder.path(), "a.wav")]);
    assert!(
        window
            .query_by_label_contains("1 channel · 48.0 kHz")
            .is_some()
    );
    click(&mut window, "Tree");
    assert!(window.query_by_label("Sampling rate").is_some());
    assert!(window.query_by_label("SamplingRate").is_none());
    click(&mut window, "Text");
    let text = &window.state().shown.as_ref().unwrap().text;
    assert!(text.contains("Complete name"));
}

#[test]
fn shows_the_version() {
    let window = start(Vec::new());
    assert!(window.query_by_label(VERSION).is_some());
}

#[test]
fn about_opens_and_closes() {
    let folder = tempfile::tempdir().unwrap();
    let mut window = start(vec![wav(folder.path(), "a.wav")]);
    click(&mut window, "About");
    assert!(
        window
            .query_by_label("Previous or next file of the folder")
            .is_some()
    );
    assert!(window.query_by_label_contains("MediaArea.net").is_some());
    click(&mut window, "Close");
    assert!(window.state().dialog.is_none());
    // From the search field as well.
    click(&mut window, "Tree");
    for key in [Key::Enter, Key::Escape] {
        window.key_press_modifiers(Modifiers::COMMAND, Key::F);
        window.run_steps(3);
        window.key_press(Key::F1);
        window.run_steps(3);
        assert!(window.state().dialog.is_some());
        window.key_press(key);
        window.run_steps(3);
        assert!(window.state().dialog.is_none(), "{key:?}");
    }
}

#[test]
fn all_details_can_be_turned_on_and_off() {
    let folder = tempfile::tempdir().unwrap();
    let mut window = start(vec![wav(folder.path(), "a.wav")]);
    click(&mut window, "All details");
    assert!(!window.state().full, "it does nothing in the summary");
    click(&mut window, "Tree");
    click(&mut window, "All details");
    assert!(window.state().full);
    click(&mut window, "All details");
    assert!(!window.state().full);
}

#[test]
fn searches_names_and_values() {
    let folder = tempfile::tempdir().unwrap();
    let mut window = start(vec![wav(folder.path(), "a.wav")]);
    click(&mut window, "Tree");
    window.key_press_modifiers(Modifiers::COMMAND, Key::F);
    window.run_steps(3);
    window.get_by_label("Search").type_text("SAMPLING");
    window.run_steps(3);
    assert!(window.query_by_label("Sampling rate").is_some());
    assert!(window.query_by_label("Complete name").is_none());
    window.get_by_label("Search").type_text(" nothing");
    window.run_steps(3);
    assert!(
        window
            .query_by_label_contains("Nothing here contains")
            .is_some()
    );
}

#[test]
fn a_single_file_opens_without_the_table() {
    let folder = folder(&["a.wav", "b.wav"]);
    let mut window = start(vec![folder.path().join("a.wav")]);
    assert_eq!(shown(&window).as_deref(), Some("a.wav"));
    assert_eq!(window.state().title, "a.wav – mediarust");
    assert!(!in_table(&window));
    assert!(window.query_by_label("Next file").is_none());
    press(&mut window, Key::ArrowRight);
    assert_eq!(shown(&window).as_deref(), Some("a.wav"));
}

#[test]
fn a_folder_opens_as_a_table() {
    let folder = folder(&["a.wav", "disc 2/b.wav"]);
    fs::write(folder.path().join("notes.xyz"), "nothing").unwrap();
    let mut window = start(vec![folder.path().to_owned()]);
    assert!(in_table(&window));
    assert_eq!(listed(&window), ["a.wav"], "not the folders inside");
    click(&mut window, "Include subfolders");
    wait_until(&mut window, "read", idle);
    assert_eq!(listed(&window), ["a.wav", "b.wav"]);
    assert!(window.query_by_label("b.wavdisc 2").is_some());
    assert!(window.query_by_label("1 other files not shown").is_some());
    assert_eq!(window.query_all_by_label("0:01").count(), 2);
    assert_eq!(shown(&window), None);
    // The first one is selected.
    press(&mut window, Key::Enter);
    assert!(!in_table(&window));
    assert_eq!(shown(&window).as_deref(), Some("a.wav"));
}

#[test]
fn subfolders_are_only_read_when_asked_for() {
    let folder = folder(&["one/a.wav", "two/b.wav"]);
    let mut window = start(vec![folder.path().to_owned()]);
    assert!(window.query_by_label_contains("in subfolders").is_some());
    click(&mut window, "Include subfolders");
    wait_until(&mut window, "read", idle);
    assert_eq!(listed(&window), ["a.wav", "b.wav"]);
    click(&mut window, "Include subfolders");
    wait_until(&mut window, "read", idle);
    assert!(listed(&window).is_empty());
    // The next folder starts without them.
    click(&mut window, "Include subfolders");
    window
        .state_mut()
        .add(vec![folder.path().join("one"), folder.path().to_owned()]);
    wait_until(&mut window, "read", |app| {
        idle(app) && app.folder.as_ref().is_some_and(|f| f.paths.len() == 2)
    });
    assert_eq!(listed(&window), ["a.wav"]);
}

#[test]
fn a_folder_shows_only_video_and_audio() {
    let folder = folder(&["a.wav"]);
    let picture = folder.path().join("cover.png");
    fs::write(&picture, include_bytes!("../../data/mediarust.png")).unwrap();
    let subtitles = "1\n00:00:01,000 --> 00:00:02,000\nHello\n";
    fs::write(folder.path().join("film.srt"), subtitles).unwrap();
    // One black pixel.
    let gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
    fs::write(folder.path().join("moving.gif"), gif).unwrap();
    let window = start(vec![folder.path().to_owned()]);
    assert_eq!(listed(&window), ["a.wav"]);
    assert!(window.query_by_label("3 other files not shown").is_some());
    // Named by the user, they are shown.
    let window = start(vec![folder.path().join("a.wav"), picture.clone()]);
    assert_eq!(listed(&window), ["a.wav", "cover.png"]);
    let window = start(vec![picture]);
    assert!(window.state().file.as_ref().unwrap().report().is_some());
}

#[test]
fn looking_for_files_can_be_stopped() {
    let folder = folder(&["a.wav", "one/b.wav"]);
    let stopped = std::sync::atomic::AtomicBool::new(true);
    jobs::scan(&[folder.path().to_owned()], true, &stopped, |event| {
        assert!(matches!(event, jobs::Event::Found(0)));
    });
}

#[test]
fn the_arrow_keys_go_through_the_folder() {
    let folder = folder(&["a.wav", "b.wav", "c.wav"]);
    let mut window = start(vec![folder.path().to_owned()]);
    press(&mut window, Key::ArrowDown);
    click(&mut window, "Open");
    assert_eq!(shown(&window).as_deref(), Some("b.wav"));
    assert!(window.query_by_label("2 of 3").is_some());
    for (key, name) in [
        (Key::ArrowRight, "c.wav"),
        (Key::ArrowRight, "c.wav"),
        (Key::ArrowLeft, "b.wav"),
        (Key::ArrowUp, "a.wav"),
        (Key::ArrowUp, "a.wav"),
        (Key::ArrowDown, "b.wav"),
    ] {
        press(&mut window, key);
        assert_eq!(shown(&window).as_deref(), Some(name), "{key:?}");
    }
    // Also after the mouse was used.
    click(&mut window, "Next file");
    assert_eq!(shown(&window).as_deref(), Some("c.wav"));
    press(&mut window, Key::ArrowLeft);
    click(&mut window, "Tree");
    press(&mut window, Key::ArrowLeft);
    assert_eq!(shown(&window).as_deref(), Some("a.wav"));
    // Back in the table, the file from the screen is selected.
    click(&mut window, "Show folder");
    assert!(in_table(&window));
    press(&mut window, Key::ArrowDown);
    press(&mut window, Key::Enter);
    assert_eq!(shown(&window).as_deref(), Some("b.wav"));
    // While typing they move the cursor.
    window.key_press_modifiers(Modifiers::COMMAND, Key::F);
    window.run_steps(3);
    press(&mut window, Key::ArrowLeft);
    assert_eq!(shown(&window).as_deref(), Some("b.wav"));
}

#[test]
fn the_table_can_be_sorted_and_closed() {
    let folder = folder(&["a.wav", "b.wav", "c.wav"]);
    // Larger than the others.
    let mut bytes = fs::read(folder.path().join("b.wav")).unwrap();
    bytes.resize(200_000, 0);
    fs::write(folder.path().join("b.wav"), bytes).unwrap();
    let mut window = start(vec![folder.path().to_owned()]);
    click(&mut window, "Size");
    assert_eq!(listed(&window), ["a.wav", "c.wav", "b.wav"]);
    click(&mut window, "Size");
    assert_eq!(listed(&window)[0], "b.wav");
    click(&mut window, "File");
    click(&mut window, "File");
    assert_eq!(listed(&window), ["c.wav", "b.wav", "a.wav"]);
    press(&mut window, Key::Escape);
    assert!(!in_table(&window));
    // It is still there.
    window.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::O);
    window.run_steps(3);
    assert!(in_table(&window));
    assert!(!window.state().picking);
    click(&mut window, "Close");
    assert!(!in_table(&window));
}

#[test]
fn the_table_fits_into_the_smallest_window() {
    let names: Vec<_> = (0..30).map(|i| format!("{i}.wav")).collect();
    let folder = folder(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let mut window = start(vec![folder.path().to_owned()]);
    window.set_size([480.0, 320.0].into());
    window.run_steps(3);
    assert!(window.get_by_label("Select folder…").rect().top() > 0.0);
    assert!(window.get_by_label("Open").rect().bottom() < 320.0);
}

#[test]
fn files_without_a_value_are_sorted_last() {
    let cell = |text: &str, number| summary::Cell {
        text: text.to_owned(),
        number,
    };
    let (small, large) = (cell("9 KiB", Some(9.0)), cell("10 KiB", Some(10.0)));
    let none = summary::Cell::default();
    for ascending in [true, false] {
        assert!(folder::compare(&small, &none, ascending).is_lt());
        assert_eq!(
            folder::compare(&small, &large, ascending).is_lt(),
            ascending
        );
    }
}

#[test]
fn several_files_go_into_the_table_once() {
    let folder = folder(&["a.wav", "b.wav"]);
    let file = |name| folder.path().join(name);
    // One named by the user is shown, even if it is not a media file.
    fs::write(file("notes.xyz"), "nothing").unwrap();
    let paths = ["a.wav", "b.wav", "a.wav", "notes.xyz"];
    let window = start(paths.map(file).into());
    assert_eq!(listed(&window), ["a.wav", "b.wav", "notes.xyz"]);
}

#[test]
fn opening_another_file_leaves_the_folder() {
    let folder = folder(&["a.wav", "b.wav"]);
    let other = tempfile::tempdir().unwrap();
    let mut window = start(vec![folder.path().to_owned()]);
    press(&mut window, Key::Enter);
    window.state_mut().add(vec![wav(other.path(), "x.wav")]);
    wait_until(&mut window, "opened", |app| {
        app.place.is_none() && idle(app)
    });
    press(&mut window, Key::ArrowRight);
    assert_eq!(shown(&window).as_deref(), Some("x.wav"));
    assert!(window.state().folder.is_some());
}

#[test]
fn the_export_menu_works_in_the_table() {
    let folder = folder(&["a.wav"]);
    let mut window = start(vec![folder.path().to_owned()]);
    let menu = |window: &Window| window.query_by_label("As JSON…").is_some();
    // The one of the toolbar is behind the table.
    window.get_all_by_label("Export").last().unwrap().click();
    window.run_steps(3);
    assert!(menu(&window));
    press(&mut window, Key::Escape);
    assert!(!menu(&window));
    assert!(in_table(&window), "Escape closes one thing at a time");
}

#[test]
fn tells_why_a_file_cannot_be_read() {
    let window = start(vec!["/nowhere/film.mkv".into()]);
    assert!(
        window
            .query_by_label_contains("cannot open /nowhere/film.mkv")
            .is_some()
    );
}

#[test]
fn copies_the_report() {
    let folder = tempfile::tempdir().unwrap();
    let mut window = start(vec![wav(folder.path(), "a.wav")]);
    window.get_by_label("Copy").click();
    window.step();
    let copied = |command: &egui::OutputCommand| match command {
        egui::OutputCommand::CopyText(text) => text.contains("Complete name"),
        _ => false,
    };
    // The click arrives in one of these frames.
    let mut found = window.output().platform_output.commands.iter().any(copied);
    window.step();
    found |= window.output().platform_output.commands.iter().any(copied);
    assert!(found);
}

#[test]
fn exports_all_files() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["a.wav", "b.wav"] {
        wav(folder.path(), name);
    }
    let window = start(vec![folder.path().to_owned()]);
    let reports = window.state().folder.as_ref().unwrap().reports();
    let json = exported(&reports, Export::Json, false);
    assert!(json.starts_with('[') && json.matches("\"media\"").count() == 2);
    let text = exported(&reports, Export::Text, false);
    assert_eq!(text.matches("Complete name").count(), 2);
}

#[test]
fn problems_are_closed_with_a_key() {
    let mut window = start(Vec::new());
    for key in [Key::Enter, Key::Escape] {
        window.state_mut().problem = Some("Cannot save x".into());
        window.run_steps(3);
        assert!(window.query_by_label("Cannot save x").is_some());
        window.key_press(key);
        window.run_steps(3);
        assert!(window.state().problem.is_none());
    }
}

/// Presses Escape, and tells whether the window wants to close.
fn escape_closes(window: &mut Window) -> bool {
    // Not `key_press`: that draws two frames, and only the last one can be looked at.
    window.key_down(Key::Escape);
    let closes = wants_to_close(window);
    window.key_up(Key::Escape);
    window.run_steps(3);
    closes
}

fn wants_to_close(window: &mut Window) -> bool {
    let mut closes = false;
    for _ in 0..4 {
        window.step();
        let mut viewports = window.output().viewport_output.values();
        closes |= viewports.any(|v| v.commands.contains(&ViewportCommand::Close));
    }
    closes
}

#[test]
fn escape_closes_the_window() {
    let folder = tempfile::tempdir().unwrap();
    assert!(escape_closes(&mut start(Vec::new())));
    let mut window = start(vec![wav(folder.path(), "a.wav")]);
    assert!(escape_closes(&mut window));
}

#[test]
fn escape_closes_smaller_things_first() {
    let folder = folder(&["a.wav"]);
    let mut window = start(vec![folder.path().to_owned()]);
    assert!(in_table(&window));
    assert!(!escape_closes(&mut window), "the table");
    assert!(!in_table(&window));

    window.state_mut().open_from_folder(0);
    wait_until(&mut window, "read", idle);
    click(&mut window, "Export");
    assert!(window.query_by_label("As JSON…").is_some());
    assert!(!escape_closes(&mut window), "the menu");
    assert!(window.query_by_label("As JSON…").is_none());

    click(&mut window, "Tree");
    window.key_press_modifiers(Modifiers::COMMAND, Key::F);
    window.run_steps(3);
    assert!(!escape_closes(&mut window), "the search");

    assert!(escape_closes(&mut window));
}

#[test]
fn holding_escape_closes_the_dialog_only() {
    let mut window = start(Vec::new());
    press(&mut window, Key::F1);
    assert!(window.state().dialog.is_some());
    for _ in 0..3 {
        window.key_down(Key::Escape);
        assert!(!wants_to_close(&mut window));
        assert!(window.state().dialog.is_none());
    }
}

#[test]
fn an_idle_window_does_not_draw() {
    let folder = tempfile::tempdir().unwrap();
    let mut window = start(vec![wav(folder.path(), "a.wav")]);
    window.run();
    let output = window.output();
    let delay = output
        .viewport_output
        .values()
        .map(|v| v.repaint_delay)
        .min();
    assert!(delay.unwrap() > Duration::from_secs(1), "{delay:?}");
}

/// Pictures for people: MEDIARUST_SCREENSHOTS names a folder for them, and
/// MEDIARUST_SAMPLES one with media files.
#[test]
fn screenshots() {
    let variable = |name| std::env::var_os(name).map(PathBuf::from);
    let (Some(out), Some(samples)) = (
        variable("MEDIARUST_SCREENSHOTS"),
        variable("MEDIARUST_SAMPLES"),
    ) else {
        eprintln!("skipped: MEDIARUST_SCREENSHOTS and MEDIARUST_SAMPLES are not set");
        return;
    };
    let mut window = start(vec![samples.clone()]);
    let save = |window: &mut Window, name: &str| {
        // Hover shows where the mouse is.
        window.event(Event::PointerGone);
        window.run_steps(3);
        let picture = window.render().unwrap();
        picture.save(out.join(format!("{name}.png"))).unwrap();
    };
    for (name, file, view, dark, size) in [
        ("summary", "avc-aac.mp4", "Summary", true, [1000.0, 700.0]),
        ("cover", "cover.m4a", "Summary", false, [1000.0, 700.0]),
        ("tree", "hevc-hdr10-ac3.mp4", "Tree", true, [1000.0, 700.0]),
        ("text", "avc-aac.mp4", "Text", false, [1000.0, 700.0]),
        ("small", "avc-aac.mp4", "Tree", false, [480.0, 320.0]),
    ] {
        window.ctx.set_theme(egui::Theme::from_dark_mode(dark));
        window.set_size(size.into());
        let rows = &window.state().folder.as_ref().unwrap().rows;
        let row = rows.iter().position(|row| row.name == file).unwrap();
        window.state_mut().open_from_folder(row);
        wait_until(&mut window, "read", idle);
        click(&mut window, view);
        save(&mut window, name);
        for (dialog, what) in [(Dialog::About, "about"), (Dialog::Folder, "folder")] {
            window.state_mut().dialog = Some(dialog);
            save(&mut window, &format!("{name}-{what}"));
        }
        window.state_mut().dialog = None;
    }
    let mut window = start(vec![samples.join("avc-aac.mp4")]);
    save(&mut window, "single");
}
