#!/usr/bin/env python3
"""Build (or refresh with --keep-mappings) the committed test coverage manifest."""
import argparse
import hashlib
import json
import pathlib

ROOT = pathlib.Path(__file__).resolve().parents[2]
OUT_DIR = ROOT / "tools" / "coverage"


def walk_keys(obj, prefix, tags):
    if isinstance(obj, dict):
        for k, v in obj.items():
            path = f"{prefix}.{k}" if prefix else k
            tags.add(path)
            walk_keys(v, path, tags)
    elif isinstance(obj, list):
        for item in obj:
            walk_keys(item, f"{prefix}[]", tags)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--keep-mappings", action="store_true")
    args = ap.parse_args()

    snap = json.loads((OUT_DIR / "go_test_inventory.json").read_text(encoding="utf-8"))
    struct_tags = json.loads((OUT_DIR / "go_struct_tags.json").read_text(encoding="utf-8"))

    manifest_path = OUT_DIR / "manifest.json"
    old_by_id = {}
    if args.keep_mappings and manifest_path.exists():
        for e in json.loads(manifest_path.read_text(encoding="utf-8")):
            old_by_id[e["id"]] = e

    entries = []
    for pkg, info in sorted(snap["packages"].items()):
        for t in info["tests"]:
            subs = [s for s in info["subtests"] if s.split("/", 1)[0] == t]
            eid = f"{pkg}::{t}"
            old = old_by_id.get(eid, {})
            entries.append({
                "id": eid,
                "kind": "go_test",
                "go_package": pkg,
                "go_test": t,
                "go_subtests": subs,
                "go_baseline_skipped": t in info.get("skipped_top_level", []),
                "rust_tests": old.get("rust_tests", []),
                "subtest_map": old.get("subtest_map", {}),
                "status": old.get("status", "pending"),
                "notes": old.get("notes", ""),
            })

    tags = set()
    cfg_ex = json.loads((ROOT / "assets" / "config.example.json").read_text(encoding="utf-8"))
    walk_keys(cfg_ex, "", tags)
    for sname, stags in struct_tags.items():
        for t in stags:
            tags.add(t)

    for key in sorted(tags):
        eid = f"config-key::{key}"
        old = old_by_id.get(eid, {})
        entries.append({
            "id": eid,
            "kind": "config_key",
            "key": key,
            "rust_tests": old.get("rust_tests", []),
            "status": old.get("status", "pending"),
            "notes": old.get("notes", ""),
        })

    endpoints = [
        ("GET", "/__logs"),
        ("GET", "/__logs/data"),
        ("GET", "/__config"),
        ("POST", "/__config"),
        ("POST", "/__reload"),
        ("POST", "/__lazyapply"),
        ("GET", "/__configs"),
        ("POST", "/__switch"),
        ("POST", "/__newconfig"),
        ("GET", "/__codexsetup.ps1"),
        ("GET", "/__codexsetup.sh"),
        ("GET", "/__groksetup.ps1"),
        ("GET", "/__groksetup.sh"),
        ("GET", "/__claudesetup.ps1"),
        ("GET", "/__claudesetup.sh"),
        ("POST", "/__renameconfig"),
        ("POST", "/__delconfig"),
        ("POST", "/__resetstats"),
        ("POST", "/__clearlogs"),
        ("GET", "/__flight"),
        ("GET", "/__flightreq"),
        ("GET", "/__recentflights"),
        ("GET", "/__lineage"),
        ("POST", "/__finishedcap"),
        ("GET", "/__uilang"),
        ("POST", "/__uilang"),
        ("POST", "/__hijackdismiss"),
        ("POST", "/v1/messages"),
        ("POST", "/v1/messages/count_tokens"),
        ("POST", "/v1/responses"),
        ("POST", "/responses"),
        ("POST", "/v1/alpha/search"),
        ("POST", "/alpha/search"),
        ("POST", "/v1/chat/completions"),
        ("POST", "/chat/completions"),
    ]
    for method, path in endpoints:
        eid = f"endpoint::{method} {path}"
        old = old_by_id.get(eid, {})
        entries.append({
            "id": eid,
            "kind": "endpoint",
            "method": method,
            "path": path,
            "rust_tests": old.get("rust_tests", []),
            "status": old.get("status", "pending"),
            "notes": old.get("notes", ""),
        })

    manifest_path.write_text(
        json.dumps(entries, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )

    asset_hashes = {}
    for p in sorted((ROOT / "assets").rglob("*")):
        if p.is_file():
            rel = p.relative_to(ROOT).as_posix()
            asset_hashes[rel] = hashlib.sha256(p.read_bytes()).hexdigest()
    (OUT_DIR / "assets.sha256.json").write_text(
        json.dumps(asset_hashes, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )

    print(json.dumps({
        "go_tests": sum(1 for e in entries if e["kind"] == "go_test"),
        "config_keys": len(tags),
        "endpoints": len(endpoints),
        "total_entries": len(entries),
        "asset_files": len(asset_hashes),
    }, indent=2))


if __name__ == "__main__":
    main()
