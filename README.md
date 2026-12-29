<img src="gui/data/mediarust.svg" alt="" width="96">

# mediarust

Shows technical details and tags of media files: a command line program and a window.
A rewrite of the most used parts of [MediaInfo](https://github.com/MediaArea/MediaInfo) in
Rust, for Linux. It needs neither MediaInfo nor FFmpeg.

[![CI](https://github.com/johnykvsky/mediarust/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/johnykvsky/mediarust/actions/workflows/ci.yml)
![Version](https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Fjohnykvsky%2Fmediarust%2Fmain%2FCargo.toml&query=%24.workspace.package.version&prefix=v&label=version&color=brightgreen)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
![Rust 1.95+](https://img.shields.io/badge/rust-1.95%2B-orange)
![Platform: Linux](https://img.shields.io/badge/platform-Linux-lightgrey)
![GUI: egui](https://img.shields.io/badge/GUI-egui-blue)

![The window with the summary of a film](screenshot.png)

## What it reads

| | |
|---|---|
| Containers | MP4/MOV, Matroska/WebM, AVI, WAV, MPEG-TS/M2TS, MPEG-PS/VOB, WMV/WMA/ASF, FLV, Ogg |
| Video | H.264, HEVC, AV1, VP8, VP9, MPEG-1/2, MPEG-4 Visual, VC-1, HDR10, basic Dolby Vision |
| Audio | AAC, MP3, AC-3, E-AC-3, TrueHD, DTS, Dolby Atmos, WMA, Opus, Vorbis, PCM |
| Lossless audio | FLAC, ALAC, Monkey's Audio, WavPack, and SACDs (DSF, DFF, and disc images) |
| Subtitles | SRT, ASS/SSA, PGS, VobSub, and text tracks in containers |
| Pictures | JPEG, PNG, GIF, WebP, HEIC, AVIF, with the camera data (EXIF) |
| Tags | ID3v1, ID3v2, APE tags, Vorbis comments, MP4, Matroska and Windows Media tags, covers, chapters |

## Download

[Releases](https://github.com/johnykvsky/mediarust/releases) have a build of both programs for
x86-64, made on Ubuntu 24.04: it needs glibc 2.39 or newer, and OpenGL for the window. To install
it for the current user, with `~/.local/bin` in your `PATH`:

```sh
tar -xzf mediarust-*-linux-x86_64.tar.gz -C ~/.local --strip-components=1
update-desktop-database ~/.local/share/applications
```

Unlike `make install` below, this does not protect your default programs: mediarust can become
the default for file types for which you never chose one.

## Build and install

```sh
make build
make install     # for you, in ~/.local
```

`make install` adds mediarust to the application menu, to "Open with", and to the right-click
menu ("Media information") of Nemo (Cinnamon) and Dolphin (KDE). Other file managers have it
in "Open with". Files keep opening with the programs they opened with before; to make sure of
that, the installer may write these programs into `~/.config/mimeapps.list`. mediarust becomes
the default only for file types that no program opened.

`make uninstall` removes everything again. For all users:
`make build && sudo make install PREFIX=/usr/local`.

The build needs Rust 1.95 and `make`, and no other libraries.

## The window

```sh
mediarust-gui film.mkv ~/Music
```

Drop a file on it, or open one. **Summary** shows the most important facts, **Tree** and
**Text** show everything, with a search for names and values. "All details" adds the raw
values. "Export" saves it all as text or JSON.

![The tree view with all details of an HDR film](screenshot-tree.png)

Open or drop a folder, or several files, to see them in a table with the basic facts. Click
a column title to sort. Double-click a file to see its details, and go through the others
with the arrow keys, or with the names at the bottom of the window. The folder button brings
the table back. "Export" in the table saves what is known about all its files.

The table has the video and audio files of the folder. Pictures, subtitles and other files
are only counted; open or drop them as files to see their details. Folders inside it are left out until you turn on "Include
subfolders", so a large drive opens quickly. Reading goes on in the background, and "Stop"
ends it.

![A folder: every file with its format, picture, audio, bit rate, length and size](screenshot-folder.png)

| Key | |
|---|---|
| Ctrl+O | Open files |
| Ctrl+Shift+O | Open a folder, or go back to it |
| Ctrl+F | Search (Tree and Text) |
| Ctrl+Shift+C | Copy the report as text |
| Arrow keys | Previous or next file of the folder |
| F1 | About mediarust: version and keys |
| Escape | Close the dialog, or mediarust |

## The command line

```sh
mediarust film.mkv                                    # text
mediarust -f film.mkv                                 # all known values
mediarust --Output=JSON film.mkv ~/Music              # JSON, also for folders
mediarust --Output='Video;%Width%x%Height%\n' *.mkv   # own format
mediarust --Output=file://template.txt film.mkv       # own format from a file
mediarust --Info-Parameters                           # names for own formats
```

In own formats, a part in brackets is written only if all of its fields are known:
`'Audio;%Format%[, %Language/String%]\n'`.

Options, field names and JSON are those of MediaInfo 26.10. The exit code is 1 if a file
could not be read.

## Speed

Compared with MediaInfo 26.10, both writing JSON:

| File | mediarust | MediaInfo | |
|---|---:|---:|---:|
| Small MP4 | 2.2 ms | 16.2 ms | 7.3× faster |
| Small JPEG | 1.3 ms | 9.3 ms | 7.1× faster |
| MP3, 8 MB | 1.6 ms | 10.3 ms | 6.3× faster |
| FLAC, 87 MB | 1.7 ms | 10.4 ms | 6.2× faster |
| MKV, 318 MB | 2.1 ms | 19.4 ms | 9.2× faster |
| MP4, 319 MB | 4.1 ms | 39.8 ms | 9.8× faster |
| MPEG-TS, 346 MB | 17.5 ms | 42.3 ms | 2.4× faster |
| VOB, 1 GB | 36.4 ms | 29.3 ms | 0.8×, slower |
| 61 small files in one call | 32 ms | 173 ms | 5.4× faster |
| Memory for a small MP4 | 4 MB | 22 MB | |
| Memory for the 61 files | 14 MB | 34 MB | |

Medians of 10 to 30 runs on a Ryzen 7 5800H, with the files already in memory, so the speed of
the disk does not count. The large files were made with ffmpeg. MediaInfo knows more formats
and reports more details, which is a part of the difference.

## Limits

- Not supported: network addresses, XML, CSV and HTML output, translations, other containers
  (MXF and so on), whole DVDs and Blu-rays, and checks of standards.
- Bit rates that are not stored in the file are estimates, as in MediaInfo, and can differ a
  little.
- A large HEIC photo is made of many tiles. They are shown as one picture with the number of
  tiles; MediaInfo lists each one.
- SACD images (`.iso`) are not in "Open with": add them in the window, or name them on the
  command line. Text in Japanese, Korean or Chinese is left out, unless the disc has it in
  English too.
- H.264 with a constant frame rate is always called constant. MediaInfo 26.10 calls some of
  these files variable.

## Development

```sh
make check                   # lints and tests
make samples && make compare # differences to the installed mediainfo; needs ffmpeg
```

`core` reads the files, `cli` and `gui` only show the result. The tables in `core/data` come
from MediaInfoLib: `python3 -I tools/make-data.py FOLDER_OF_MEDIAINFOLIB`.

## License

MIT, see [LICENSE](LICENSE). Field names, tables and parts of the logic come from MediaInfo,
Copyright (c) MediaArea.net SARL, and stay under its BSD-2-Clause license, see
[LICENSE-MediaInfo](LICENSE-MediaInfo).
