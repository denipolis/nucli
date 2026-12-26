#!/usr/bin/env python3
import json
import pathlib
import subprocess
import sys

sys.stdout.reconfigure(encoding="utf-8")
args = ["cargo", "metadata", "--format-version", "1", "--locked"]
if len(sys.argv) > 1:
    args += ["--filter-platform", sys.argv[1]]
metadata = json.loads(subprocess.check_output(args))
NAMES = ("LICEN", "COPYING", "NOTICE", "THIRD_PARTY_NOTICES", "OFL", "FONT_NOTICE")
linked = {node["id"] for node in metadata["resolve"]["nodes"]} - set(metadata["workspace_members"])
for package in sorted(metadata["packages"], key=lambda item: item["name"]):
    if package["id"] not in linked:
        continue
    print("=" * 72)
    print(f'{package["name"]} {package["version"]} ({package.get("license") or "see files"})')
    folder = pathlib.Path(package["manifest_path"]).parent
    paths = [*folder.iterdir(), *folder.glob("THIRD_PARTY_LICENSES/*/*"), *folder.glob("fonts/*.txt")]
    for path in sorted(paths):
        if path.is_file() and path.name.upper().startswith(NAMES):
            print(f"\n--- {path.relative_to(folder).as_posix()}\n")
            print(path.read_text(encoding="utf-8", errors="replace"))
