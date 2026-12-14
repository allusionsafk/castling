"""Writes THIRD-PARTY.txt: every crate in the Windows app, with its licence text."""
import json
import subprocess
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).parent.parent
TARGET = "x86_64-pc-windows-msvc"
run = lambda *a: subprocess.run(a, cwd=ROOT, capture_output=True, text=True, encoding="utf-8", check=True).stdout
used = set(run("cargo", "tree", "--target", TARGET, "-e", "normal", "--prefix", "none", "--format", "{p}").splitlines())
used = {" ".join(line.split()[:2]) for line in used if line}
texts, lines = defaultdict(list), []
for p in sorted(json.loads(run("cargo", "metadata", "--format-version", "1"))["packages"], key=lambda p: p["name"]):
    label = f"{p['name']} v{p['version']}"
    if label not in used or p["name"] == "castling":
        continue
    lines.append(f"{label}  {p['license'] or 'see below'}  {p['repository'] or ''}".rstrip())
    home = Path(p["manifest_path"]).parent
    for f in sorted([*home.iterdir(), *home.glob("fonts/*.txt")]):
        if f.is_file() and (f.parent.name == "fonts" or f.name.lower().startswith(("license", "licence", "copying", "notice", "unlicense"))):
            texts["\n".join(x.rstrip() for x in f.read_text("utf-8", "replace").strip().splitlines())].append(label)
out = ["Castling is built with these open-source components.", "", *lines, ""]
for text, crates in texts.items():
    out += ["=" * 78, ", ".join(dict.fromkeys(crates)), "", text, ""]
(ROOT / "THIRD-PARTY.txt").write_text("\n".join(out), "utf-8", newline="\n")
print(len(lines), "components,", len(texts), "licence texts")
