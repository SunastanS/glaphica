#!/usr/bin/env python3
"""Build with the installed skill and Glaphica's fixed table layout."""
import argparse
import os
from pathlib import Path
import runpy

root = Path(__file__).resolve().parent
skill = Path(os.environ.get("CODEX_HOME", str(Path.home() / ".codex"))) / "skills/developer-dashboard"
dashboard = runpy.run_path(str(skill / "scripts/dashboard.py"))
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--expected-snapshot")
parser.add_argument("--rebaseline", action="store_true")
parser.add_argument("--reason")
parser.add_argument("--authorization")
args = parser.parse_args()
output = dashboard["build"](
    root / "dashboard.json", root / "index.html",
    template=root / "template.html", **vars(args),
)
print(output)
print("snapshot_sha256:", dashboard["snapshot_hash"](root / "dashboard.snapshot.json"))
