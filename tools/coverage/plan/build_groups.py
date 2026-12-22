#!/usr/bin/env python3
"""Generate deterministic disjoint test-group plans and fragment ownership for all 695 manifest IDs.

Outputs (parent-owned, outside maps/ so merge_maps.py ignores them):
  tools/coverage/plan/translate_groups.json
  tools/coverage/plan/logview_groups.json
  tools/coverage/plan/proxy_groups.json
  tools/coverage/plan/ownership.json  -> { "<fragment_filename>": ["<manifest_id>", ...] }

Verifies that the ownership map partitions all 695 manifest IDs exactly once.
"""
import json
import pathlib
from collections import defaultdict

ROOT = pathlib.Path(__file__).resolve().parents[3]
COV = ROOT / "tools" / "coverage"
PLAN_DIR = COV / "plan"


def load(name):
    return json.loads((COV / name).read_text(encoding="utf-8"))


def split_main_tests(go_tests_meta, names, n_parts=3):
    ordered = sorted(names)
    chunk = (len(ordered) + n_parts - 1) // n_parts
    out = []
    for i in range(n_parts):
        part = ordered[i * chunk : (i + 1) * chunk]
        if part:
            out.append((f"main_test.go#part{i + 1}", part))
    return out


def lpt_pack(buckets, n_groups):
    groups = [[] for _ in range(n_groups)]
    sizes = [0] * n_groups
    for label, names in sorted(buckets, key=lambda kv: (-len(kv[1]), kv[0])):
        idx = sizes.index(min(sizes))
        groups[idx].append((label, names))
        sizes[idx] += len(names)
    return groups


def make_groups(pkg, manifest, sources, group_defs):
    by_id = {e["id"]: e for e in manifest if e.get("go_package") == pkg}
    result = {}
    seen = set()
    for gname, items in group_defs.items():
        ids = []
        files = set()
        meta_tests = []
        for label, tnames in items:
            files.add(label)
            for tn in tnames:
                eid = f"{pkg}::{tn}"
                assert eid in by_id, f"unknown test {eid}"
                assert eid not in seen, f"duplicate test {eid}"
                seen.add(eid)
                ids.append(eid)
                meta = sources[pkg][tn]
                meta_tests.append({
                    "go_test": tn,
                    "id": eid,
                    "file": meta["file"],
                    "start_line": meta["start_line"],
                    "end_line": meta["end_line"],
                    "go_subtests": by_id[eid].get("go_subtests", []),
                })
        result[gname] = {
            "go_test_ids": sorted(ids),
            "assigned_ids": sorted(ids),
            "go_tests": sorted(meta_tests, key=lambda x: x["id"]),
            "files": sorted(files),
            "test_count": len(ids),
            "subtest_count": sum(len(t["go_subtests"]) for t in meta_tests),
        }
    expected = set(by_id.keys())
    assert seen == expected, f"{pkg} test partition mismatch: missing={len(expected - seen)} extra={len(seen - expected)}"
    return result


def build():
    PLAN_DIR.mkdir(parents=True, exist_ok=True)
    manifest = load("manifest.json")
    sources = load("go_test_sources.json")

    # --- translate: 16 atomic test files in 5 domain-coherent groups ---
    t_meta = {
        tn: (meta["file"], tn)
        for tn, meta in sources["internal/translate"].items()
    }
    by_tfile = defaultdict(list)
    for tn, (fn, _) in t_meta.items():
        by_tfile[fn].append(tn)
    tf = lambda short: sorted(by_tfile[f"internal/translate/{short}"])

    t_defs = {
        "t_core": [("internal/translate/responses_test.go", tf("responses_test.go")),
                   ("internal/translate/search_guard_evidence_test.go", tf("search_guard_evidence_test.go"))],
        "t_tools": [("internal/translate/responses_tools_test.go", tf("responses_tools_test.go")),
                    ("internal/translate/additional_tools_test.go", tf("additional_tools_test.go")),
                    ("internal/translate/dualside_test.go", tf("dualside_test.go")),
                    ("internal/translate/responses_seq_test.go", tf("responses_seq_test.go"))],
        "t_adaptive": [("internal/translate/off2low_test.go", tf("off2low_test.go")),
                       ("internal/translate/none2low_test.go", tf("none2low_test.go")),
                       ("internal/translate/mid_conversation_developer_test.go", tf("mid_conversation_developer_test.go"))],
        "t_streams": [("internal/translate/chat_test.go", tf("chat_test.go")),
                      ("internal/translate/responses_adaptive_test.go", tf("responses_adaptive_test.go")),
                      ("internal/translate/responses_effort_echo_test.go", tf("responses_effort_echo_test.go"))],
        "t_search": [("internal/translate/search_endpoint_test.go", tf("search_endpoint_test.go")),
                     ("internal/translate/search_envelope_test.go", tf("search_envelope_test.go")),
                     ("internal/translate/responses_grok_compat_test.go", tf("responses_grok_compat_test.go")),
                     ("internal/translate/dsml_test.go", tf("dsml_test.go"))],
    }
    translate_groups = make_groups("internal/translate", manifest, sources, t_defs)
    for ep in [
        "endpoint::POST /v1/responses",
        "endpoint::POST /responses",
        "endpoint::POST /v1/chat/completions",
        "endpoint::POST /chat/completions",
    ]:
        translate_groups["t_core"]["assigned_ids"].append(ep)
        translate_groups["t_core"]["assigned_ids"].sort()
    for ep in ["endpoint::POST /v1/alpha/search", "endpoint::POST /alpha/search"]:
        translate_groups["t_search"]["assigned_ids"].append(ep)
        translate_groups["t_search"]["assigned_ids"].sort()

    # --- logview: 3 domain groups + 27 /__* endpoint IDs partitioned ---
    l_meta = sources["internal/logview"]
    lf = lambda short: sorted(tn for tn, m in l_meta.items() if m["file"] == f"internal/logview/{short}")
    l_defs = {
        "l_scripts": [(s, lf(s)) for s in [
            "claude_script_test.go", "codex_script_test.go", "grok_script_test.go",
            "codex_test.go", "claude_test.go",
        ]],
        "l_api_lang": [(s, lf(s)) for s in ["api_test.go", "lang_test.go", "preview_test.go"]],
        "l_page_grok_doc": [(s, lf(s)) for s in ["page_test.go", "grok_test.go", "doc_test.go", "parse_test.go"]],
    }
    # fix labels to full path form
    for k in l_defs:
        l_defs[k] = [(f"internal/logview/{lbl}", names) for lbl, names in l_defs[k]]
    logview_groups = make_groups("internal/logview", manifest, sources, l_defs)
    l_endpoints = {
        "l_scripts": [
            "endpoint::GET /__codexsetup.ps1", "endpoint::GET /__codexsetup.sh",
            "endpoint::GET /__groksetup.ps1", "endpoint::GET /__groksetup.sh",
            "endpoint::GET /__claudesetup.ps1", "endpoint::GET /__claudesetup.sh",
        ],
        "l_api_lang": [
            "endpoint::GET /__logs", "endpoint::GET /__logs/data",
            "endpoint::GET /__config", "endpoint::POST /__config",
            "endpoint::POST /__reload", "endpoint::POST /__lazyapply",
            "endpoint::POST /__resetstats", "endpoint::POST /__clearlogs",
            "endpoint::GET /__flight", "endpoint::GET /__flightreq",
            "endpoint::GET /__recentflights", "endpoint::GET /__lineage",
            "endpoint::POST /__finishedcap", "endpoint::GET /__uilang",
            "endpoint::POST /__uilang", "endpoint::POST /__hijackdismiss",
        ],
        "l_page_grok_doc": [
            "endpoint::GET /__configs", "endpoint::POST /__switch",
            "endpoint::POST /__newconfig", "endpoint::POST /__renameconfig",
            "endpoint::POST /__delconfig",
        ],
    }
    for g, eps in l_endpoints.items():
        for ep in eps:
            assert ep in {e["id"] for e in manifest}, f"unknown endpoint {ep}"
            logview_groups[g]["assigned_ids"].append(ep)
        logview_groups[g]["assigned_ids"].sort()

    # --- proxy: 32 files, main_test.go split into 3 chunks, LPT-packed into 6 groups ---
    p_meta = sources["internal/proxy"]
    by_pfile = defaultdict(list)
    for tn, meta in p_meta.items():
        by_pfile[meta["file"]].append(tn)
    main_names = by_pfile["internal/proxy/main_test.go"]
    p_buckets = []
    for fn, names in sorted(by_pfile.items()):
        if fn == "internal/proxy/main_test.go":
            continue
        p_buckets.append((fn, sorted(names)))
    for label, names in split_main_tests(p_meta, main_names, 3):
        p_buckets.append((f"internal/proxy/{label}", names))
    p_packed = lpt_pack(p_buckets, 6)
    p_defs = {}
    for i, bucket_list in enumerate(p_packed, 1):
        p_defs[f"p_part{i}"] = bucket_list
    proxy_groups = make_groups("internal/proxy", manifest, sources, p_defs)
    for ep in ["endpoint::POST /v1/messages", "endpoint::POST /v1/messages/count_tokens"]:
        proxy_groups["p_part1"]["assigned_ids"].append(ep)
    proxy_groups["p_part1"]["assigned_ids"].sort()

    for fname, obj in [
        ("translate_groups.json", translate_groups),
        ("logview_groups.json", logview_groups),
        ("proxy_groups.json", proxy_groups),
    ]:
        (PLAN_DIR / fname).write_text(
            json.dumps(obj, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n"
        )

    ownership = {
        "docgen.json": sorted(e["id"] for e in manifest if e.get("go_package") == "internal/docgen"),
        "jsonutil.json": sorted(e["id"] for e in manifest if e.get("go_package") == "internal/jsonutil"),
        "config.json": sorted(
            e["id"] for e in manifest
            if e.get("go_package") == "internal/config" or e["kind"] == "config_key"
        ),
        "platform.json": sorted(e["id"] for e in manifest if e.get("go_package") == "internal/platform"),
        "recorder.json": sorted(e["id"] for e in manifest if e.get("go_package") == "internal/recorder"),
    }
    for g, info in translate_groups.items():
        ownership[f"translate_{g}.json"] = info["assigned_ids"]
    for g, info in logview_groups.items():
        ownership[f"logview_{g}.json"] = info["assigned_ids"]
    for g, info in proxy_groups.items():
        ownership[f"proxy_{g}.json"] = info["assigned_ids"]

    all_assigned = [eid for ids in ownership.values() for eid in ids]
    all_ids = {e["id"] for e in manifest}
    assert len(all_assigned) == len(set(all_assigned)), "duplicate IDs in ownership plan"
    assert set(all_assigned) == all_ids, f"ownership misses {len(all_ids - set(all_assigned))} IDs"

    (PLAN_DIR / "ownership.json").write_text(
        json.dumps(ownership, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n"
    )

    print("ownership partitions all", len(all_ids), "manifest IDs across", len(ownership), "fragments")
    for g, info in translate_groups.items():
        print(f"  translate_{g}: {info['test_count']} tests, {info['subtest_count']} subs, total assigned {len(info['assigned_ids'])}")
    for g, info in logview_groups.items():
        print(f"  logview_{g}: {info['test_count']} tests, {info['subtest_count']} subs, total assigned {len(info['assigned_ids'])}")
    for g, info in proxy_groups.items():
        print(f"  proxy_{g}: {info['test_count']} tests, {info['subtest_count']} subs, total assigned {len(info['assigned_ids'])}")


if __name__ == "__main__":
    build()
