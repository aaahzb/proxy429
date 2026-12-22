#!/usr/bin/env python3
"""Run reference Go golden-vector generators via `go test -overlay`.

Does NOT write anything into the Go repository. Overlay maps virtual
`*_test.go` files inside each target Go package to real files in
`tools/golden/src/`. Golden JSONL outputs land in `golden/` in this repo.

Usage:
  python tools/golden/run_golden.py [--go-repo PATH]
"""
import argparse
import json
import os
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
SRC_DIR = ROOT / "tools" / "golden" / "src"
GOLDEN_OUT = ROOT / "golden"

PKGS = ["jsonutil", "config", "platform", "translate", "recorder", "proxy"]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--go-repo", default=r"D:\SynologyDrive\LIFE\InProgress\260919老婆机会\proxy429开源")
    ap.add_argument("--packages", nargs="*", default=PKGS)
    args = ap.parse_args()

    go_repo = pathlib.Path(args.go_repo)
    GOLDEN_OUT.mkdir(parents=True, exist_ok=True)

    replace = {}
    for pkg in PKGS:
        for f in sorted(SRC_DIR.glob(f"{pkg}_*.go")):
            # Use forward-slash normalized absolute paths for overlay
            virtual = (go_repo / "internal" / pkg / f"zz_port_golden_{f.name}").resolve().as_posix()
            real = f.resolve().as_posix()
            # Overlay expects OS-native or clean paths; on Windows use backslash-free clean paths
            # Go's overlay handles both, but filepath.IsLocal / path cleaning works best with native separators
            # on Windows. Let's use native absolute path strings without any BOM.
            import ntpath
            if sys.platform == "win32":
                virtual = ntpath.abspath(str(go_repo / "internal" / pkg / f"zz_port_golden_{f.name}"))
                real = ntpath.abspath(str(f))
            replace[virtual] = real

    overlay_path = SRC_DIR.parent / "overlay.json"
    overlay_path.write_text(
        json.dumps({"Replace": replace}, indent=2), encoding="utf-8"
    )

    env = dict(os.environ)
    env["PORT_GOLDEN_CORPUS"] = str((ROOT / "tools" / "golden" / "corpus.json").resolve())
    env["PORT_GOLDEN_OUT"] = str(GOLDEN_OUT.resolve())
    env.setdefault("GOPROXY", "https://goproxy.cn,direct")

    target_pkgs = ["./internal/" + p for p in args.packages]
    cmd = [
        "go", "test",
        "-overlay=" + str(overlay_path),
        "-count=1",
        "-timeout=600s",
        "-v",
        "-run=^TestPortGolden",
    ] + target_pkgs

    print("Running:", " ".join(cmd))
    proc = subprocess.run(cmd, cwd=str(go_repo), env=env, capture_output=True, text=True, encoding="utf-8", errors="replace")
    out = proc.stdout + "\n" + proc.stderr
    (SRC_DIR.parent / "last_run.log").write_text(out, encoding="utf-8")
    print(out[-12000:])
    if proc.returncode != 0:
        print("Golden generation FAILED with exit", proc.returncode, file=sys.stderr)
        return proc.returncode

    summary = {}
    for f in sorted(GOLDEN_OUT.glob("*.jsonl")):
        lines = sum(1 for line in f.open("r", encoding="utf-8") if line.strip())
        summary[f.name] = lines
    print(json.dumps(summary, indent=2))
    print("Total golden records:", sum(summary.values()))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
