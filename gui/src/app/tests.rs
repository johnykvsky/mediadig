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
    wait_until(&mut window, "ready", |app| app.jobs.is_empty());
    window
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

fn selected(window: &Window) -> Option<String> {
    let app = window.state();
    app.position().map(|at| app.items[at].name.clone())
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
    assert!(window.query_by_label(NAME).is_some());
}

#[test]
fn about_opens_and_closes() {
    let folder = tempfile::tempdir().unwrap();
    let mut window = start(vec![wav(folder.path(), "a.wav")]);
    click(&mut window, "About");
    assert!(window.query_by_label("Previous or next file").is_some());
    assert!(window.query_by_label_contains("MediaArea.net").is_some());
    window.key_press(Key::Delete);
    window.run_steps(3);
    assert_eq!(window.state().items.len(), 1, "the list is behind it");
    click(&mut window, "Close");
    assert!(!window.state().about);
    // From the search field as well.
    click(&mut window, "Tree");
    for key in [Key::Enter, Key::Escape] {
        window.key_press_modifiers(Modifiers::COMMAND, Key::F);
        window.run_steps(3);
        window.key_press(Key::F1);
        window.run_steps(3);
        assert!(window.state().about);
        window.key_press(key);
        window.run_steps(3);
        assert!(!window.state().about, "{key:?}");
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
fn folders_and_the_keyboard() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["a.wav", "b.wav", "c.wav"] {
        wav(folder.path(), name);
    }
    let mut window = start(vec![folder.path().to_owned()]);
    assert_eq!(selected(&window).as_deref(), Some("a.wav"));
    click(&mut window, "b.wav");
    window.key_press(Key::ArrowDown);
    window.run_steps(3);
    assert_eq!(selected(&window).as_deref(), Some("c.wav"));
    window.key_press(Key::Delete);
    window.run_steps(3);
    assert_eq!(selected(&window).as_deref(), Some("b.wav"));
    click(&mut window, "Clear");
    assert!(window.query_by_label_contains("Drop media files").is_some());
}

#[test]
fn opening_a_file_again_does_not_add_it_twice() {
    let folder = tempfile::tempdir().unwrap();
    let file = wav(folder.path(), "a.wav");
    let mut window = start(vec![file.clone(), file.clone()]);
    window.state_mut().analyse(vec![file]);
    wait_until(&mut window, "read", |app| app.jobs.is_empty());
    assert_eq!(window.state().items.len(), 1);
    assert_eq!(selected(&window).as_deref(), Some("a.wav"));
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
    let items = window.state().items.iter();
    let reports: Vec<_> = items.map(|i| i.report.clone().unwrap()).collect();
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
    let mut window = start(vec![samples]);
    for (name, file, view, dark, size) in [
        ("summary", "avc-aac.mp4", "Summary", true, [1000.0, 700.0]),
        ("cover", "cover.m4a", "Summary", false, [1000.0, 700.0]),
        ("tree", "hevc-hdr10-ac3.mp4", "Tree", true, [1000.0, 700.0]),
        ("text", "avc-aac.mp4", "Text", false, [1000.0, 700.0]),
        ("small", "avc-aac.mp4", "Tree", false, [480.0, 320.0]),
    ] {
        let id = window
            .state()
            .items
            .iter()
            .find(|i| i.name == file)
            .unwrap()
            .id;
        window.state_mut().selected = Some(id);
        window.ctx.set_theme(egui::Theme::from_dark_mode(dark));
        window.set_size(size.into());
        window.run_steps(3);
        click(&mut window, view);
        // Hover shows where the mouse is.
        window.event(Event::PointerGone);
        window.run_steps(3);
        let picture = window.render().unwrap();
        picture.save(out.join(format!("{name}.png"))).unwrap();
        window.state_mut().about = true;
        window.run_steps(3);
        let picture = window.render().unwrap();
        picture.save(out.join(format!("{name}-about.png"))).unwrap();
        window.state_mut().about = false;
    }
}
