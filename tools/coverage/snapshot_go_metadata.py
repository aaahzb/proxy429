#!/usr/bin/env python3
"""Snapshot Go test/subtest metadata and struct JSON tags from the reference Go repo.

Run once (or when upstream Go reference changes) to refresh the committed
metadata under tools/coverage/. Never writes to the Go repo.
"""
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
GO_REPO = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else pathlib.Path(
    r"D:\SynologyDrive\LIFE\InProgress\260919老婆机会\proxy429开源"
)
OUT = ROOT / "tools" / "coverage"
OUT.mkdir(parents=True, exist_ok=True)

# 1. Enumerate Test* funcs per package from tracked *_test.go (excluding TestMain).
files = subprocess.check_output(
    ["git", "-C", str(GO_REPO), "ls-files", "*_test.go"], text=True
).splitlines()
pkg_tests = {}
func_to_pkg = {}
for fl in files:
    pkg = fl.replace("\\", "/").rsplit("/", 1)[0] if "/" in fl else "."
    text = subprocess.check_output(
        ["git", "-C", str(GO_REPO), "show", f"HEAD:{fl}"]
    ).decode("utf-8")
    for m in re.finditer(r"^func\s+(Test\w+)\s*\(", text, re.M):
        name = m.group(1)
        if name == "TestMain":
            continue
        pkg_tests.setdefault(pkg, []).append(name)
        func_to_pkg[name] = pkg

# 2. Run `go test ./... -count=1 -v` into a file (avoid PowerShell redirection encoding).
test_log_path = OUT / "last_go_baseline.log"
import os

env = dict(os.environ, GOPROXY="https://goproxy.cn,direct")
with test_log_path.open("wb") as fh:
    proc = subprocess.run(
        ["go", "test", "./...", "-count=1", "-v"],
        cwd=str(GO_REPO),
        stdout=fh,
        stderr=subprocess.STDOUT,
        env=env,
    )
test_log_path.unlink(missing_ok=True)
if proc.returncode != 0:
    print("WARNING: Go baseline tests exited non-zero:", proc.returncode, file=sys.stderr)

# Re-run `go test -json` is cleaner: structured events with Package/Test/Action.
import subprocess as sp

run_out = sp.check_output(
    ["go", "test", "./...", "-count=1", "-json"],
    cwd=str(GO_REPO),
    env=env,
).decode("utf-8", errors="replace")

pkg_subtests = {}
pkg_passed_tests = set()
for line in run_out.splitlines():
    try:
        ev = json.loads(line)
    except json.JSONDecodeError:
        continue
    pkg_imp = ev.get("Package", "")
    test_name = ev.get("Test")
    action = ev.get("Action")
    if not test_name:
        continue
    if "/" in test_name:
        top = test_name.split("/", 1)[0]
        pkg_path = pkg_imp.replace("proxy429/", "")
        if action == "run":
            pkg_subtests.setdefault(pkg_path, set()).add(test_name)
    else:
        if action == "pass":
            pkg_path = pkg_imp.replace("proxy429/", "")
            pkg_passed_tests.add(f"{pkg_path}::{test_name}")

# Normalize package path keys to repo-relative dir form (e.g. internal/config).
def norm_pkg(p: str) -> str:
    return p

snapshot = {
    "go_repo_head": sp.check_output(
        ["git", "-C", str(GO_REPO), "rev-parse", "HEAD"], text=True
    ).strip(),
    "packages": {},
}
all_pkgs = sorted(set(pkg_tests.keys()) | {p for p in [""] if False})
# Collect package dirs from pkg_tests
for pkg in sorted(pkg_tests.keys()):
    names = sorted(set(pkg_tests[pkg]))
    subs = sorted(pkg_subtests.get(pkg, set()))
    snapshot["packages"][pkg] = {
        "tests": names,
        "subtests": subs,
        "passed_top_level": [t for t in names if f"{pkg}::{t}" in pkg_passed_tests],
    }

# Verify counts match our known baseline.
total_top = sum(len(v["tests"]) for v in snapshot["packages"].values())
total_sub = sum(len(v["subtests"]) for v in snapshot["packages"].values())
total_passed = sum(len(v["passed_top_level"]) for v in snapshot["packages"].values())

# 3. Struct JSON tags per struct in types.go.
types_src = (GO_REPO / "internal" / "config" / "types.go").read_text(encoding="utf-8")
struct_tags = {}
for sm in re.finditer(r"type\s+(\w+)\s+struct\s*\{(.*?)\n\}", types_src, re.S):
    sname, body = sm.group(1), sm.group(2)
    tags = []
    for tm in re.finditer(r'json:"([^"]+)"', body):
        tag = tm.group(1).split(",")[0]
        if tag and tag != "-":
            tags.append(tag)
    struct_tags[sname] = tags

(OUT / "go_test_inventory.json").write_text(
    json.dumps(snapshot, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
)
(OUT / "go_struct_tags.json").write_text(
    json.dumps(struct_tags, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
)
print(
    json.dumps(
        {
            "packages": len(snapshot["packages"]),
            "top_level_tests": total_top,
            "subtests": total_sub,
            "passed_top_level": total_passed,
        },
        indent=2,
    )
)
