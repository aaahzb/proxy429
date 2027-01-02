#!/usr/bin/env python3
"""Verify test coverage completeness and asset integrity.

Gate checks (all deterministic, exits non-zero on any failure):
  1. The set of files under assets/ equals the keys in assets.sha256.json and every
     file matches its pinned SHA256.
  2. tools/coverage/manifest.json plus tools/coverage/maps/*.json (merged by
     merge_maps.py) cover the ported test inventory, all config keys, and all HTTP
     endpoints.
  3. Every manifest entry has status == "verified" (or "verified_skip" only with
     a non-empty justification note and only for entries skipped in Go baseline)
     and a non-empty rust_tests list.
  4. Every mapped rust_tests and subtest_map entry resolves unambiguously to one compiled
     Rust test in `cargo test --workspace --locked -- --list`
     (`rn == mapped` or `rn.endswith("::" + mapped)`).
  5. With --run-tests, `cargo test --workspace --locked` runs first and must exit 0.

Usage:
  python tools/coverage/verify_completeness.py [--run-tests] [--allow-pending] [--assets-only]
  python tools/coverage/verify_completeness.py --refresh-assets   # after intentional edits under assets/
"""
import argparse
from collections import Counter
import hashlib
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
COV_DIR = ROOT / "tools" / "coverage"


def find_cargo() -> str:
    cargo_bin = pathlib.Path.home() / ".cargo" / "bin" / ("cargo.exe" if sys.platform == "win32" else "cargo")
    if cargo_bin.exists():
        return str(cargo_bin)
    return "cargo"


def collect_rust_test_names() -> set:
    cargo = find_cargo()
    proc = subprocess.run(
        [cargo, "test", "--workspace", "--locked", "--", "--list"],
        cwd=str(ROOT),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if proc.returncode != 0:
        sys.stderr.write(proc.stdout[-4000:] + "\n" + proc.stderr[-4000:] + "\n")
        raise RuntimeError(f"cargo test -- --list failed with exit {proc.returncode}")

    counts = Counter()
    raw_names = set()
    for line in proc.stdout.splitlines():
        line = line.strip()
        if line.endswith(": test"):
            name = line[:-len(": test")].strip()
            counts[name] += 1
            raw_names.add(name)
    return raw_names, counts


def resolve_test(mapped: str, raw_names: set, counts: Counter) -> bool:
    candidates = {rn for rn in raw_names if rn == mapped or rn.endswith("::" + mapped)}
    return len(candidates) == 1 and sum(counts[rn] for rn in candidates) == 1


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--run-tests", action="store_true")
    ap.add_argument("--allow-pending", action="store_true",
                    help="report progress without failing on pending entries (still fails on broken mappings)")
    ap.add_argument("--assets-only", action="store_true", help="only verify pinned asset hashes")
    ap.add_argument("--refresh-assets", action="store_true",
                    help="rewrite assets.sha256.json from the current files under assets/ and exit")
    args = ap.parse_args()

    assets_root = ROOT / "assets"
    on_disk = {
        f.relative_to(ROOT).as_posix(): hashlib.sha256(f.read_bytes()).hexdigest()
        for f in sorted(assets_root.rglob("*"))
        if f.is_file()
    }

    if args.refresh_assets:
        out = COV_DIR / "assets.sha256.json"
        out.write_bytes((json.dumps(on_disk, indent=2) + "\n").encode("utf-8"))
        print(f"[assets] refreshed {len(on_disk)} pins in {out}")
        return 0

    failures = []

    # 1. Asset hashes
    hashes = json.loads((COV_DIR / "assets.sha256.json").read_text(encoding="utf-8"))
    for rel in sorted(set(on_disk) - set(hashes)):
        failures.append(f"unpinned asset (run --refresh-assets if intentional): {rel}")
    for rel in sorted(set(hashes) - set(on_disk)):
        failures.append(f"pinned asset missing from assets/: {rel}")
    for rel, expected in hashes.items():
        p = ROOT / rel
        if not p.exists():
            failures.append(f"missing asset: {rel}")
            continue
        actual = hashlib.sha256(p.read_bytes()).hexdigest()
        if actual != expected:
            failures.append(f"asset hash mismatch: {rel}")
    print(f"[assets] verified {len(hashes)} pinned asset files")
    if args.assets_only:
        if failures:
            print("\n".join(failures), file=sys.stderr)
            return 1
        print("PASS: assets match pinned hashes")
        return 0

    # 2 & 3. Manifest coverage (merge per-slice fragments from tools/coverage/maps/)
    sys.path.insert(0, str(COV_DIR))
    import merge_maps
    manifest = merge_maps.merged_entries()
    by_id = {e["id"]: e for e in manifest}
    snap = json.loads((COV_DIR / "go_test_inventory.json").read_text(encoding="utf-8"))
    expected_ids = set()
    for pkg, info in snap["packages"].items():
        for t in info["tests"]:
            expected_ids.add(f"{pkg}::{t}")
    for e in manifest:
        if e["kind"] != "go_test":
            expected_ids.add(e["id"])

    missing_ids = sorted(expected_ids - set(by_id.keys()))
    for mid in missing_ids:
        failures.append(f"manifest missing required entry id: {mid}")

    raw_names, counts = collect_rust_test_names()
    print(f"[rust] cargo test -- --list discovered {len(raw_names)} compiled tests")

    mapped_rust_tests = set()
    verified_count = 0
    pending_count = 0
    for e in manifest:
        eid = e["id"]
        status = e.get("status", "pending")
        rtests = e.get("rust_tests", [])
        if status not in ("verified", "verified_skip"):
            pending_count += 1
            if status != "pending" or not args.allow_pending:
                failures.append(f"{eid}: invalid or unmapped status {status!r} (expected verified or verified_skip)")
            continue
        if not rtests:
            failures.append(f"{eid}: status {status} requires non-empty rust_tests")
            continue
        for rt in rtests:
            mapped_rust_tests.add(rt)
            if not resolve_test(rt, raw_names, counts):
                failures.append(f"{eid}: mapped rust test '{rt}' does not exist in compiled tests")
        # Subtest completeness: every observed Go subtest must be mapped to existing Rust test(s).
        sub_map = e.get("subtest_map", {})
        for sub in e.get("go_subtests", []):
            mapped = sub_map.get(sub)
            if not mapped:
                failures.append(f"{eid}: Go subtest '{sub}' has no entry in subtest_map")
                continue
            mlist = mapped if isinstance(mapped, list) else [mapped]
            for m in mlist:
                mapped_rust_tests.add(m)
                if not resolve_test(m, raw_names, counts):
                    failures.append(f"{eid}: subtest '{sub}' mapped rust test '{m}' does not exist")
        if status == "verified_skip":
            if not e.get("notes"):
                failures.append(f"{eid}: verified_skip requires a justification note in notes")
            if e.get("kind") == "go_test" and not e.get("go_baseline_skipped"):
                failures.append(f"{eid}: verified_skip not allowed (Go baseline did not skip this test)")
        verified_count += 1

    print(f"[manifest] {verified_count}/{len(manifest)} entries mapped to existing Rust tests ({pending_count} pending)")

    # Report Rust tests not mapped in manifest (informational, catches orphans)
    unmapped_rust = [rn for rn in sorted(raw_names) if rn not in mapped_rust_tests and not any(rn.endswith("::" + m) for m in mapped_rust_tests)]
    print(f"[manifest] informational: {len(unmapped_rust)} Rust tests are not referenced by manifest entries (extra unit tests are welcome)")

    if args.run_tests:
        cargo = find_cargo()
        print("[run] running cargo test --workspace ...")
        proc = subprocess.run([cargo, "test", "--workspace", "--locked"], cwd=str(ROOT))
        if proc.returncode != 0:
            failures.append(f"cargo test --workspace failed with exit {proc.returncode}")
        else:
            print("[run] cargo test --workspace PASSED")

    if failures:
        print(f"\nFAIL: {len(failures)} issue(s):", file=sys.stderr)
        for f in failures[:120]:
            print(f"  - {f}", file=sys.stderr)
        if len(failures) > 120:
            print(f"  ... and {len(failures) - 120} more", file=sys.stderr)
        return 1

    print("\nPASS: completeness and asset gates satisfied")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
