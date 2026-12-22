#!/usr/bin/env python3
"""Merge per-slice coverage fragments in tools/coverage/maps/*.json.

Each fragment is a JSON object mapping full manifest entry IDs (for example
`internal/translate::TestFoo` or `config-key::listen` or `endpoint::GET /__logs`)
to `{rust_tests: [...], subtest_map: {...}, status: "verified", notes: "..."}`.

Workers own disjoint fragment files so parallel work never edits one shared
manifest file. Duplicate entry ownership across fragments is an error.
"""
import json
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
COV_DIR = ROOT / "tools" / "coverage"
MAPS_DIR = COV_DIR / "maps"
OWNERSHIP_PATH = COV_DIR / "plan" / "ownership.json"


def load_ownership():
    if OWNERSHIP_PATH.exists():
        return json.loads(OWNERSHIP_PATH.read_text(encoding="utf-8-sig"))
    return {}


def check_fragment_allowed_ids(frag_name, data):
    ownership = load_ownership()
    if ownership and frag_name not in ownership:
        raise ValueError(
            f"{frag_name}: fragment filename is not registered in tools/coverage/plan/ownership.json "
            f"(use only the fragment filename assigned in your brief; never invent translate.json/logview.json/proxy.json)"
        )
    if frag_name not in ownership:
        return
    allowed = set(ownership[frag_name])
    extra = sorted(set(data.keys()) - allowed)
    if extra:
        raise ValueError(
            f"{frag_name}: maps {len(extra)} ID(s) outside its assigned ownership, e.g. {extra[:5]}"
        )


def merged_entries():
    base_path = COV_DIR / "manifest.json"
    base = {e["id"]: dict(e) for e in json.loads(base_path.read_text(encoding="utf-8"))}
    # Reset to pending before applying fragments
    for e in base.values():
        e["rust_tests"] = []
        if "subtest_map" in e or e.get("kind") == "go_test":
            e["subtest_map"] = {}
        e["status"] = "pending"
        e["notes"] = ""

    seen_owner = {}
    if MAPS_DIR.exists():
        for frag in sorted(MAPS_DIR.glob("*.json")):
            data = json.loads(frag.read_text(encoding="utf-8-sig"))
            if not isinstance(data, dict):
                raise ValueError(f"{frag} must contain a JSON object")
            check_fragment_allowed_ids(frag.name, data)
            for eid, patch in data.items():
                if eid not in base:
                    raise ValueError(f"{frag.name}: unknown manifest entry id '{eid}'")
                if eid in seen_owner and seen_owner[eid] != frag.name:
                    raise ValueError(
                        f"entry '{eid}' mapped in both {seen_owner[eid]} and {frag.name}"
                    )
                seen_owner[eid] = frag.name
                e = base[eid]
                for k in ("rust_tests", "subtest_map", "status", "notes"):
                    if k in patch:
                        e[k] = patch[k]
    return [base[k] for k in sorted(base.keys())]


def main():
    entries = merged_entries()
    out = COV_DIR / "manifest.merged.json"
    out.write_text(json.dumps(entries, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"merged {len(entries)} entries into {out}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:
        print(f"merge_maps error: {exc}", file=sys.stderr)
        raise SystemExit(1)
