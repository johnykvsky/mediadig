#!/usr/bin/env python3
"""Builds core/data from the tables of MediaInfoLib. Usage: make-data.py MEDIAINFOLIB_FOLDER

Only needed again to take over newer upstream tables."""
import pathlib, sys

text = pathlib.Path(sys.argv[1]) / "Source/Resource/Text"
out = pathlib.Path(__file__).resolve().parent.parent / "core/data"


def rows(name):
    for line in (text / name).read_text(encoding="utf-8-sig").splitlines():
        if line.strip():
            yield line.split(";")


labels = {}
for r in rows("Language/DefaultLanguage.csv"):
    if len(r) > 1:
        labels[r[0]] = ";".join(r[1:])

for kind in ["General", "Video", "Audio", "Text", "Image", "Menu"]:
    lines = []
    for r in rows(f"Stream/{kind}.csv"):
        r += [""] * 5
        name, unit, options = r[0], r[2], r[3].ljust(5)
        base, _, suffix = name.partition("/")
        label = labels.get(base) or base.replace("_", " ")
        if suffix and not suffix.startswith("String"):
            label += "/" + labels.get(suffix, suffix)
        lines.append(f"{name};{unit};{options[0]}{options[4].strip() or 'N'};{label}")
    (out / f"fields_{kind.lower()}.csv").write_text("\n".join(lines) + "\n")

lines = []
for path in sorted((text / "DataBase").glob("CodecID_*.csv")):
    _, kind, family = path.stem.split("_")
    if family not in ("Matroska", "Mpeg4", "Riff") or kind in ("General", "Other"):
        continue
    for r in rows(f"DataBase/{path.name}"):
        r += [""] * 4
        if r[1]:
            lines.append(f"{family};{kind};{r[0]};{r[1]};{r[2]};{r[3]}")
(out / "codec_ids.csv").write_text("\n".join(lines) + "\n")

two = {r[0]: r[1] for r in rows("DataBase/Iso639_1.csv") if len(r) > 1}
lines = [f"{three};{short};{labels.get('Language_' + short, short)}" for three, short in two.items()]
(out / "languages.csv").write_text("\n".join(sorted(lines)) + "\n")
