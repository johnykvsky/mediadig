//! Runs the real program.
#![expect(clippy::unwrap_used, reason = "a failure here is a failed test")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn run(args: &[&str], files: &[&Path]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mediarust"));
    command.args(args).args(files).output().unwrap()
}

fn text(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn subtitles(folder: &Path, name: &str) -> PathBuf {
    let path = folder.join(name);
    std::fs::write(&path, "1\n00:00:01,000 --> 00:00:02,000\nOne\n").unwrap();
    path
}

#[test]
fn text_json_and_templates() {
    let folder = tempfile::tempdir().unwrap();
    let file = subtitles(folder.path(), "a.srt");
    let output = run(&[], &[&file]);
    assert!(output.status.success());
    assert!(text(&output).starts_with("General\nComplete name"));
    let json = text(&run(&["--output=json"], &[&file]));
    assert!(json.contains("\"@type\":\"Text\""), "{json}");
    let line = text(&run(
        &["--Output=Text;%Format%, %Events_Total%\\n"],
        &[&file],
    ));
    assert_eq!(line, "SubRip, 1\n");
    let template = folder.path().join("template");
    std::fs::write(&template, "General;%Format% \nText;%Format%\n").unwrap();
    let option = format!("--Output=file://{}", template.display());
    assert_eq!(text(&run(&[&option], &[&file])), "SubRip SubRip\n");
}

#[test]
fn a_missing_file_does_not_stop_the_others() {
    let folder = tempfile::tempdir().unwrap();
    let file = subtitles(folder.path(), "a.srt");
    let output = run(&[], &[Path::new("/nowhere/x.mkv"), &file]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output).contains("SubRip"));
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(errors.contains("/nowhere/x.mkv"), "{errors}");
}

#[test]
fn unusual_names() {
    use std::os::unix::ffi::OsStrExt;
    let folder = tempfile::tempdir().unwrap();
    let odd = folder.path().join(std::ffi::OsStr::from_bytes(b"\xFF.srt"));
    std::fs::rename(subtitles(folder.path(), "a.srt"), &odd).unwrap();
    assert!(run(&["--Output=JSON"], &[&odd]).status.success());
    // Looks like an option.
    subtitles(folder.path(), "-f.srt");
    let mut command = Command::new(env!("CARGO_BIN_EXE_mediarust"));
    let output = command
        .current_dir(folder.path())
        .args(["--", "-f.srt"])
        .output();
    assert!(output.unwrap().status.success());
}

#[test]
fn folders_and_the_log_file() {
    let folder = tempfile::tempdir().unwrap();
    let media = folder.path().join("media");
    std::fs::create_dir(&media).unwrap();
    subtitles(&media, "a.srt");
    subtitles(&media, "b.srt");
    let log = folder.path().join("log");
    let option = format!("--LogFile={}", log.display());
    let output = run(&["--Output=General;%FileName% ", &option], &[&media]);
    assert_eq!(text(&output), "a b \n");
    assert_eq!(std::fs::read_to_string(log).unwrap(), "a b \n");
}

#[test]
fn wrong_options_are_errors() {
    for args in [&["--nonsense", "x"][..], &[], &["--Output=Nothing;x", "x"]] {
        let output = run(args, &[]);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(!output.stderr.is_empty());
    }
    assert!(text(&run(&["--help"], &[])).starts_with("Usage"));
    assert!(text(&run(&["--Info-Parameters"], &[])).contains("DisplayAspectRatio"));
}
