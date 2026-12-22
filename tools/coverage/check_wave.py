#!/usr/bin/env python3
"""Parent-side per-wave artifact verification (run after worker(s) report completion).

Never trusts self-reports:
  1. Checks git working-tree changes are confined to allowed paths (--allow-dir / --allow-file).
  2. Checks src/ has no unimplemented!() or todo!() outside test cfg modules and no .tmp* dirs left behind.
  3. Runs `cargo test -p <crate> --locked --offline` itself and requires exit 0.
  4. Runs `cargo test -p <crate> -- --list` and verifies mapped rust_tests/subtest_map resolve
     uniquely and every go_subtest on verified entries is mapped; reports pending entries.

Usage:
  python tools/coverage/check_wave.py --crate p429-jsonutil --allow-dir crates/jsonutil \
      --allow-file tools/coverage/maps/jsonutil.json --fragments jsonutil.json
"""
import argparse
import json
import pathlib
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "coverage"))
import merge_maps  # noqa: E402


def find_cargo():
    p = pathlib.Path.home() / ".cargo" / "bin" / ("cargo.exe" if sys.platform == "win32" else "cargo")
    return str(p) if p.exists() else "cargo"


def norm_rel(p):
    return p.replace("\\", "/")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--crate", required=True)
    ap.add_argument("--allow-dir", action="append", default=[])
    ap.add_argument("--allow-file", action="append", default=[])
    ap.add_argument("--fragments", required=True, help="comma-separated fragment filenames in maps/")
    ap.add_argument("--skip-git-scope", action="store_true")
    args = ap.parse_args()

    failures = []
    allow_dirs = [norm_rel(d).rstrip("/") + "/" for d in args.allow_dir]
    allow_files = {norm_rel(f) for f in args.allow_file}

    if not args.skip_git_scope:
        proc = subprocess.run(
            ["git", "status", "--porcelain", "-z"], cwd=str(ROOT), capture_output=True
        )
        raw = proc.stdout.decode("utf-8", errors="replace")
        entries = [e for e in raw.split("\x00") if e]
        changed = []
        for e in entries:
            path = e[3:]
            if " -> " in path:
                path = path.split(" -> ", 1)[1]
            path = norm_rel(path)
            if path.endswith("/"):
                changed.append(path[:-1])
            else:
                changed.append(path)
        for path in changed:
            if any(path.startswith(d) or (path + "/").startswith(d) for d in allow_dirs) or path in allow_files:
                continue
            # untracked directories reported with trailing slash by --porcelain: check children via prefix match
            if any(d.startswith(path + "/") for d in allow_dirs):
                continue
            failures.append(f"git scope escape: {path}")
        print(f"[git] {len(changed)} changed path entries checked against allowed scope")

    for d in args.allow_dir:
        base = ROOT / d
        if not base.exists():
            failures.append(f"allowed dir missing: {d}")
            continue
        for p in base.rglob("*"):
            name = p.name
            if p.is_dir() and (name.startswith(".tmp") or name.startswith("tmp_")):
                failures.append(f"leftover temp dir not cleaned: {norm_rel(p.relative_to(ROOT))}")

    src_dir = ROOT / "crates" / args.crate.replace("p429-", "", 1) / "src"
    if not src_dir.exists():
        matches = list((ROOT / "crates").glob("*/src"))
        src_dir = next(
            (s for s in matches if s.parent.joinpath("Cargo.toml").exists() and f'name = "{args.crate}"' in s.parent.joinpath("Cargo.toml").read_text(encoding="utf-8")),
            src_dir,
        )
    if src_dir.exists():
        for rs in src_dir.rglob("*.rs"):
            text = rs.read_text(encoding="utf-8", errors="replace")
            in_test_cfg = False
            for i, line in enumerate(text.splitlines(), 1):
                code = line.split("//", 1)[0]
                if "#[cfg(test)]" in line:
                    in_test_cfg = True
                if in_test_cfg:
                    continue
                if "unimplemented!(" in code or "todo!(" in code:
                    failures.append(f"{norm_rel(rs.relative_to(ROOT))}:{i}: forbidden macro in src: {code.strip()[:80]}")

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

    print(f"[cargo] running cargo test -p {args.crate} --locked --offline ...")
    t0 = time.time()
    tproc = subprocess.run(
        [cargo, "test", "-p", args.crate, "--locked", "--offline"],
        cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    log_path = log_dir / f"check-{args.crate}-{stamp}.log"
    log_path.write_text(tproc.stdout + "\n--- STDERR ---\n" + tproc.stderr, encoding="utf-8")
    dt = time.time() - t0
    if tproc.returncode != 0:
        failures.append(f"cargo test -p {args.crate} failed with exit {tproc.returncode} (log: {log_path})")
        tail = "\n".join((tproc.stdout + "\n" + tproc.stderr).splitlines()[-60:])
        print(tail, file=sys.stderr)
    else:
        print(f"[cargo] cargo test -p {args.crate} PASSED in {dt:.1f}s (log: {log_path})")
        for line in tproc.stdout.splitlines():
            if line.startswith("test result:"):
                print("  " + line.strip())

    lproc = subprocess.run(
        [cargo, "test", "-p", args.crate, "--locked", "--offline", "--", "--list"],
        cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    raw_list = []
    for line in lproc.stdout.splitlines():
        line = line.strip()
        if line.endswith(": test"):
            raw_list.append(line[:-len(": test")].strip())
    print(f"[list] {len(raw_list)} compiled tests in crate {args.crate}")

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
                    failures.append(f"{fn} {eid}: rust test '{rt}' does not uniquely resolve in --list")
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
                failures.append(f"{fn} {eid}: verified_skip used (only allowed if Go skipped and env truly absent)")

    print(f"[fragments] {len(frag_data)} fragment(s): {verified} verified entries, {pending} pending entries")

    if failures:
        print(f"\nCHECK_WAVE FAIL ({len(failures)} issues):", file=sys.stderr)
        for f in failures[:80]:
            print("  - " + f, file=sys.stderr)
        return 1
    print("\nCHECK_WAVE PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
