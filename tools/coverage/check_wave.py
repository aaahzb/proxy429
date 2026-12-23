#!/usr/bin/env python3
"""Parent-side artifact verification for `src/` owners and parallel test workers.

Never trusts worker self-reports:
  1. Git scope checks:
     - every changed/untracked path must be under --allow-dir or equal an --allow-file;
     - unless --allow-src is passed, subject crate `src/`, `tests/support/`, `tests/golden_*.rs`,
       `Cargo.toml`, `Cargo.lock`, `assets/`, and `golden/` are forbidden to change.
  2. Subject crate directory hygiene: no leftover `.tmp*` or `tmp_*` directories; no
     `unimplemented!(` or `todo!(` in `src/` (excluding `src/tests` / `src/test_support` files).
  3. Runs cargo test itself (`--runs N`, default 1) for the whole crate or only the given
     `--test-target <name>` integration test targets (so sibling unfinished test files never compile).
     Fails on non-zero exit code or on any `ignored` tests (unless --allow-ignored).
  4. Collects `--list` names from those same targets and verifies every `verified` fragment
     entry maps existing unique Rust tests and covers 100% of its `go_subtests`.

Examples:
  # Whole-crate src/ owner:
  python tools/coverage/check_wave.py --crate p429-platform --allow-src --runs 2 \
      --allow-dir crates/platform --allow-file tools/coverage/maps/platform.json \
      --allow-dir crates/jsonutil --allow-dir crates/config --fragments platform.json

  # Parallel test worker owning only tests/t_core.rs and maps/translate_t_core.json:
  python tools/coverage/check_wave.py --crate p429-translate --runs 2 --test-target t_core \
      --allow-file crates/translate/tests/t_core.rs \
      --allow-file tools/coverage/maps/translate_t_core.json \
      --fragments translate_t_core.json
"""
import argparse
import json
import pathlib
import re
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "coverage"))
import merge_maps  # noqa: E402

RESULT_RE = re.compile(r"test result: ok\.\s+(\d+) passed;\s+(\d+) failed;\s+(\d+) ignored")


def find_cargo():
    p = pathlib.Path.home() / ".cargo" / "bin" / ("cargo.exe" if sys.platform == "win32" else "cargo")
    return str(p) if p.exists() else "cargo"


def norm_rel(p):
    return str(p).replace("\\", "/")


def locate_crate_dir(crate_name):
    for manifest in sorted((ROOT / "crates").glob("*/Cargo.toml")):
        text = manifest.read_text(encoding="utf-8")
        for line in text.splitlines():
            s = line.strip()
            if s.startswith("name") and "=" in s:
                val = s.split("=", 1)[1].strip().strip('"')
                if val == crate_name:
                    return manifest.parent
    raise SystemExit(f"cannot locate crate directory for {crate_name}")


def git_changed_entries():
    """Return list of (status_xy, normalized_rel_path) from `git status --porcelain -z`."""
    proc = subprocess.run(
        ["git", "status", "--porcelain", "-z", "--untracked-files=all"],
        cwd=str(ROOT),
        capture_output=True,
    )
    raw = proc.stdout.decode("utf-8", errors="replace")
    out = []
    for e in raw.split("\x00"):
        if not e or len(e) < 4:
            continue
        xy = e[:2]
        path = e[3:]
        if " -> " in path:
            path = path.split(" -> ", 1)[1]
        out.append((xy, norm_rel(path)))
    return out


def git_changed_paths():
    return sorted({p for _, p in git_changed_entries()})


def is_sibling_test_artifact(xy, path, crate_rel):
    """Only UNTRACKED (??) sibling test files/fragments qualify; tracked files and src/ never qualify."""
    if xy != "??":
        return False
    maps_prefix = "tools/coverage/maps/"
    if path.startswith(maps_prefix) and path.endswith(".json") and "/" not in path[len(maps_prefix):]:
        return True
    tests_prefix = f"{crate_rel}/tests/"
    if not path.startswith(tests_prefix) or not path.endswith(".rs"):
        return False
    rel = path[len(tests_prefix):]
    parts = rel.split("/")
    # tests/<group>.rs (exact top-level group file, not support_smoke.rs or golden_*.rs which belong to src/ owner)
    if len(parts) == 1:
        return rel not in ("support_smoke.rs",) and not rel.startswith("golden_") and rel != "support.rs"
    # tests/<group>/<...>.rs — group subdirectory, never tests/support/ or tests/fixtures/
    if len(parts) >= 2 and parts[0] not in ("support", "fixtures") and not parts[0].startswith("golden_"):
        return True
    return False


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--crate", required=True)
    ap.add_argument("--allow-dir", action="append", default=[])
    ap.add_argument("--allow-file", action="append", default=[])
    ap.add_argument("--fragments", default="", help="comma-separated fragment filenames in maps/ (optional only with --allow-src Stage A)")
    ap.add_argument("--test-target", action="append", default=[], help="integration target in tests/<name>.rs")
    ap.add_argument("--runs", type=int, default=1)
    ap.add_argument("--allow-src", action="store_true", help="allow changes under crate src/ and tests/support/")
    ap.add_argument("--allow-ignored", action="store_true")
    ap.add_argument("--skip-git-scope", action="store_true")
    ap.add_argument("--allow-sibling-test-artifacts", action="store_true",
                    help="ignore untracked sibling tests/<group>.rs, tests/<group>/*.rs and maps/*.json in git scope check (tracked files still strictly checked)")
    args = ap.parse_args()

    failures = []
    crate_dir_path = locate_crate_dir(args.crate)
    crate_rel = norm_rel(crate_dir_path.relative_to(ROOT))

    allow_dirs = [norm_rel(d).rstrip("/") + "/" for d in args.allow_dir]
    allow_files = {norm_rel(f) for f in args.allow_file}

    protected_prefixes = []
    protected_files = {"Cargo.toml", "Cargo.lock"}
    protected_prefixes += ["assets/", "golden/"]
    if not args.allow_src:
        protected_prefixes.append(f"{crate_rel}/src/")
        protected_prefixes.append(f"{crate_rel}/tests/support/")

    if not args.skip_git_scope:
        entries = git_changed_entries()
        changed = []
        ignored_siblings = 0
        for xy, path in entries:
            if args.allow_sibling_test_artifacts and is_sibling_test_artifact(xy, path, crate_rel):
                ignored_siblings += 1
                continue
            changed.append(path)
        for path in changed:
            if path in protected_files:
                failures.append(f"protected file modified: {path}")
                continue
            if any(path.startswith(p) for p in protected_prefixes):
                failures.append(f"protected path modified by non-owner: {path}")
                continue
            if not args.allow_src and (
                path == f"{crate_rel}/tests" or path.startswith(f"{crate_rel}/tests/golden_")
            ):
                failures.append(f"golden test file modified by test worker: {path}")
                continue
            if any(path.startswith(d) for d in allow_dirs) or path in allow_files:
                continue
            failures.append(f"git scope escape: {path}")
        print(f"[git] {len(changed)} changed path entries checked ({ignored_siblings} untracked sibling test artifacts ignored); protected prefixes enforced")

    if crate_dir_path.exists():
        for p in crate_dir_path.rglob("*"):
            name = p.name
            if p.is_dir() and (name.startswith(".tmp") or name.startswith("tmp_")):
                failures.append(f"leftover temp dir not cleaned: {norm_rel(p.relative_to(ROOT))}")

    src_dir = crate_dir_path / "src"
    if src_dir.exists():
        for rs in src_dir.rglob("*.rs"):
            rel_parts = rs.relative_to(src_dir).parts
            if rel_parts and (rel_parts[0] == "tests" or "test_support" in rel_parts[0]):
                continue
            text = rs.read_text(encoding="utf-8", errors="replace")
            for i, line in enumerate(text.splitlines(), 1):
                code = line.split("//", 1)[0]
                if "unimplemented!(" in code or "todo!(" in code:
                    failures.append(f"{norm_rel(rs.relative_to(ROOT))}:{i}: forbidden macro in src: {code.strip()[:80]}")

    if not args.fragments.strip() and not args.allow_src:
        failures.append("--fragments is required for Stage B test workers (only --allow-src Stage A may omit it)")

    frag_names = [f.strip() for f in args.fragments.split(",") if f.strip()]
    maps_dir = ROOT / "tools" / "coverage" / "maps"
    frag_data = {}
    for fn in frag_names:
        fp = maps_dir / fn
        if not fp.exists():
            failures.append(f"missing fragment file: tools/coverage/maps/{fn}")
            continue
        try:
            data = json.loads(fp.read_text(encoding="utf-8-sig"))
        except Exception as e:
            failures.append(f"{fn}: invalid JSON: {e}")
            continue
        try:
            merge_maps.check_fragment_allowed_ids(fn, data)
        except Exception as e:
            failures.append(str(e))
        frag_data[fn] = data

    base_manifest = json.loads((ROOT / "tools" / "coverage" / "manifest.json").read_text(encoding="utf-8"))
    by_id = {e["id"]: e for e in base_manifest}

    cargo = find_cargo()
    log_dir = ROOT / ".baseline"
    log_dir.mkdir(exist_ok=True)
    stamp = time.strftime("%Y%m%d-%H%M%S")

    targets = args.test_target
    total_passed = 0
    for run_idx in range(1, args.runs + 1):
        t0 = time.time()
        base_cmd = [cargo, "test", "-p", args.crate, "--locked", "--offline"]
        if targets:
            for t in targets:
                base_cmd += ["--test", t]
        print(f"[cargo] run {run_idx}/{args.runs}: {' '.join(base_cmd[1:])}")
        tproc = subprocess.run(
            base_cmd, cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        log_path = log_dir / f"check-{args.crate}-run{run_idx}-{stamp}.log"
        log_path.write_text(tproc.stdout + "\n--- STDERR ---\n" + tproc.stderr, encoding="utf-8")
        dt = time.time() - t0
        run_passed = 0
        run_ignored = 0
        for line in tproc.stdout.splitlines():
            m = RESULT_RE.search(line.strip())
            if m:
                run_passed += int(m.group(1))
                run_ignored += int(m.group(3))
        if tproc.returncode != 0:
            failures.append(f"cargo test run {run_idx} failed with exit {tproc.returncode} (log: {log_path})")
            tail = "\n".join((tproc.stdout + "\n" + tproc.stderr).splitlines()[-60:])
            print(tail, file=sys.stderr)
        else:
            print(f"[cargo] run {run_idx} PASSED in {dt:.1f}s: {run_passed} passed, {run_ignored} ignored (log: {log_path})")
        if run_ignored > 0 and not args.allow_ignored:
            failures.append(f"run {run_idx}: {run_ignored} tests ignored/#[ignore]d — not allowed")
        total_passed += run_passed

    lcmd = [cargo, "test", "-p", args.crate, "--locked", "--offline"]
    if targets:
        for t in targets:
            lcmd += ["--test", t]
    lcmd += ["--", "--list"]
    lproc = subprocess.run(
        lcmd, cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8", errors="replace"
    )
    raw_list = []
    if lproc.returncode != 0:
        failures.append(f"cargo --list failed with exit {lproc.returncode}")
        print(lproc.stderr[-3000:], file=sys.stderr)
    else:
        for line in lproc.stdout.splitlines():
            line = line.strip()
            if line.endswith(": test"):
                raw_list.append(line[:-len(": test")].strip())
    print(f"[list] {len(raw_list)} compiled tests in checked targets")

    def resolve(m):
        cand = {rn for rn in raw_list if rn == m or rn.endswith("::" + m)}
        return len(cand) == 1

    verified = 0
    pending = 0
    for fn, data in frag_data.items():
        for eid, patch in data.items():
            if eid not in by_id:
                failures.append(f"{fn}: unknown manifest id {eid}")
                continue
            status = patch.get("status", "pending")
            rtests = patch.get("rust_tests", [])
            smap = patch.get("subtest_map", {})
            if status == "pending" or not rtests:
                pending += 1
                print(f"[pending] {eid} (in {fn})")
                continue
            verified += 1
            for rt in rtests:
                if not resolve(rt):
                    failures.append(f"{fn} {eid}: rust test '{rt}' does not uniquely resolve in checked --list")
            for sub in by_id[eid].get("go_subtests", []):
                m = smap.get(sub)
                if not m:
                    failures.append(f"{fn} {eid}: go_subtest '{sub}' missing from subtest_map")
                    continue
                mlist = m if isinstance(m, list) else [m]
                for mm in mlist:
                    if not resolve(mm):
                        failures.append(f"{fn} {eid}: subtest '{sub}' mapped rust test '{mm}' does not resolve")
            if status == "verified_skip":
                failures.append(f"{fn} {eid}: verified_skip used (not allowed for executable tests on this host)")

    print(f"[fragments] {len(frag_data)} fragment(s): {verified} verified entries, {pending} pending entries")
    print(f"[total] summed passed count across {args.runs} run(s): {total_passed}")

    if failures:
        print(f"\nCHECK_WAVE FAIL ({len(failures)} issues):", file=sys.stderr)
        for f in failures[:80]:
            print("  - " + f, file=sys.stderr)
        return 1
    print("\nCHECK_WAVE PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
