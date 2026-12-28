#!/usr/bin/env python3
"""Compares mediarust with MediaInfo. Usage: compare.py FILE...

Prints for each file the fields that differ: "-" is MediaInfo, "+" is mediarust."""
import json, pathlib, subprocess, sys

ours = pathlib.Path(__file__).resolve().parent.parent / "target/debug/mediarust"
IGNORED = {"File_Modified_Date_Local", "File_Created_Date", "File_Created_Date_Local"}


def tracks(program, path):
    out = subprocess.run([program, "--Output=JSON", path], capture_output=True, text=True)
    media = json.loads(out.stdout)["media"] if out.stdout.strip() else None
    seen, result = {}, {}
    for track in (media or {}).get("track", []):
        kind = track.pop("@type")
        track.pop("@typeorder", None)
        seen[kind] = seen.get(kind, 0) + 1
        extra = track.pop("extra", {})
        fields = {k: v for k, v in track.items() if k not in IGNORED}
        fields.update({f"extra.{k}": v for k, v in extra.items()})
        result[f"{kind}{seen[kind]}"] = fields
    return result


same = different = 0
for path in sys.argv[1:]:
    theirs, own = tracks("mediainfo", path), tracks(str(ours), path)
    lines = []
    for track in sorted(theirs.keys() | own.keys()):
        a, b = theirs.get(track, {}), own.get(track, {})
        for key in sorted(a.keys() | b.keys()):
            if a.get(key) == b.get(key):
                same += 1
                continue
            different += 1
            if key in a:
                lines.append(f"  - {track}.{key} = {str(a[key])[:100]}")
            if key in b:
                lines.append(f"  + {track}.{key} = {str(b[key])[:100]}")
    print(f"{path}: {'same' if not lines else ''}")
    print("\n".join(lines), end="\n" if lines else "")
print(f"{same} values are the same, {different} differ")
