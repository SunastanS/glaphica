#!/usr/bin/env python3
"""Build with the installed skill and Glaphica's fixed table layout."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy

root = Path(__file__).resolve().parent
skill = Path(os.environ.get("CODEX_HOME", str(Path.home() / ".codex"))) / "skills/developer-dashboard"
publisher = skill / "scripts/dashboard.py"
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--expected-snapshot")
parser.add_argument("--rebaseline", action="store_true")
parser.add_argument("--reason")
parser.add_argument("--authorization")
args = parser.parse_args()
source, snapshot = root / "dashboard.json", root / "dashboard.snapshot.json"
if publisher.is_file():
    dashboard = runpy.run_path(str(publisher))
    print(dashboard["build"](source, root / "index.html", template=root / "template.html", **vars(args)))
else:
    # A checkout can publish ordinary progress offline, but cannot migrate a baseline.
    if args.rebaseline or hashlib.sha256(snapshot.read_bytes()).hexdigest() != args.expected_snapshot:
        parser.error("offline updates require an unchanged snapshot SHA and a stable baseline")
    def identities(d):
        return (d["schema_version"], d["baseline"], [(s["id"], s["title"], [
            tuple(i[k] for k in ("id", "title", "acceptance", "weight")) for i in s["items"]
        ]) for s in d["streams"]])
    old, new = (json.loads(p.read_bytes()) for p in (snapshot, source))
    if identities(old) != identities(new):
        parser.error("install the dashboard publisher for an authorized baseline migration")
    data = json.dumps(new, ensure_ascii=False, separators=(",", ":")).replace("<", "\\u003c")
    for path, content in [(root / "index.html", (root / "template.html").read_text().replace("__DASHBOARD_DATA__", data)),
                          (snapshot, source.read_text())]:
        tmp = path.with_suffix(path.suffix + ".tmp")
        tmp.write_text(content)
        tmp.replace(path)
print("snapshot_sha256:", hashlib.sha256(snapshot.read_bytes()).hexdigest())
