//! The command line program. Options are those of `mediainfo`.

use mediarust_core::output::{self, Template};
use mediarust_core::{Report, files_below, open};
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
Usage: mediarust [OPTIONS] FILE...

Shows technical details and tags of media files. Folders are searched for files.

Options:
  -f, --Full                Show all known values
      --Output=JSON         Write JSON with the field names of MediaInfo
      --Output=KIND;TEXT    Fill a template for General, Video, Audio, Text,
                            Image or Menu, for example
                            --Output='Video;%Width%x%Height%\\n'
      --Output=file://PATH  Read templates from a file, one line for each kind
      --LogFile=PATH        Write to this file as well
      --Info-Parameters     List the fields that templates can use
  -h, --Help                Show this help
      --Version             Show the version
      --                    Everything after this is a file name

Options can be written in lower case. The exit code is 1 if a file could not be read.
";

enum Format {
    Text,
    Json,
    Template(Template),
}

struct Options {
    full: bool,
    format: Format,
    log: Option<PathBuf>,
    paths: Vec<PathBuf>,
}

enum Command {
    Print(String),
    Run(Options),
}

fn parse(args: impl Iterator<Item = OsString>) -> Result<Command, String> {
    let mut options = Options {
        full: false,
        format: Format::Text,
        log: None,
        paths: Vec::new(),
    };
    let mut only_files = false;
    for arg in args {
        // File names do not have to be valid text, options do.
        let text = arg.to_str().filter(|a| a.starts_with('-') && *a != "-");
        let Some(text) = text.filter(|_| !only_files) else {
            options.paths.push(arg.into());
            continue;
        };
        let (name, value) = match text.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (text, None),
        };
        match (name.to_lowercase().as_str(), value) {
            ("--", None) => only_files = true,
            ("-h" | "--help", _) => return Ok(Command::Print(HELP.to_owned())),
            ("--version", _) => {
                let version = env!("CARGO_PKG_VERSION");
                return Ok(Command::Print(format!("mediarust {version}\n")));
            }
            ("--info-parameters", _) => return Ok(Command::Print(output::field_names())),
            ("-f" | "--full", None | Some("1")) => options.full = true,
            ("--output" | "--inform", Some(value)) => options.format = format(value)?,
            ("--logfile", Some(path)) if !path.is_empty() => options.log = Some(path.into()),
            _ => return Err(format!("unknown option {text}; see --help")),
        }
    }
    if options.paths.is_empty() {
        return Err("no file given; see --help".to_owned());
    }
    Ok(Command::Run(options))
}

fn format(value: &str) -> Result<Format, String> {
    if value.is_empty() || value.eq_ignore_ascii_case("text") {
        return Ok(Format::Text);
    }
    if value.eq_ignore_ascii_case("json") {
        return Ok(Format::Json);
    }
    if let Some(path) = value.strip_prefix("file://") {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
        return Template::parse_file(&text).map(Format::Template);
    }
    if let Some((kind, path)) = value.split_once(";file://") {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
        return Template::parse(&format!("{kind};{text}")).map(Format::Template);
    }
    Template::parse(value).map(Format::Template)
}

fn render(options: &Options, reports: &[Report]) -> String {
    match &options.format {
        Format::Text => {
            let texts = reports.iter().map(|r| output::text(r, options.full));
            texts.collect::<Vec<_>>().join("\n")
        }
        Format::Json if reports.is_empty() => String::new(),
        Format::Json => output::json(reports),
        Format::Template(template) => {
            let mut text: String = reports.iter().map(|r| template.render(r)).collect();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text
        }
    }
}

fn run(options: &Options) -> Result<bool, String> {
    let mut reports = Vec::new();
    let mut fine = true;
    let mut complain = |problem: String| {
        eprintln!("mediarust: {problem}");
        fine = false;
    };
    for path in &options.paths {
        let files = match files_below(path) {
            Ok(files) => files,
            Err(error) => {
                complain(format!("cannot read {}: {error}", path.display()));
                continue;
            }
        };
        for file in files {
            match open(&file) {
                Ok(report) => reports.push(report),
                Err(error) => complain(error.to_string()),
            }
        }
    }
    let text = render(options, &reports);
    if let Some(log) = &options.log {
        std::fs::write(log, &text).map_err(|e| format!("cannot write {}: {e}", log.display()))?;
    }
    print(&text)?;
    Ok(fine)
}

/// A closed pipe, as with `| head`, is not a problem.
fn print(text: &str) -> Result<(), String> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(format!("cannot write: {e}")),
        _ => Ok(()),
    }
}

fn main() -> ExitCode {
    let result = match parse(std::env::args_os().skip(1)) {
        Ok(Command::Print(text)) => print(&text).map(|()| true),
        Ok(Command::Run(options)) => run(&options),
        Err(problem) => Err(problem),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(problem) => {
            eprintln!("mediarust: {problem}");
            ExitCode::FAILURE
        }
    }
}
