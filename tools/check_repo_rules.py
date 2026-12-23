#!/usr/bin/env python3
"""Repository rule gate for pure-Rust main (runs offline in CI on every platform).

Enforces:
  1. Pure Rust tree: no tracked/source .go files, go.mod, or go.sum outside ignored build dirs.
  2. Hard rule 1 (model names in coding-tool configs): CLAUDE.md keeps the verbatim rules,
     all 6 setup script templates keep the prohibition comments and LF/no-BOM hygiene,
     and console script generator/server .rs files keep the verbatim comment markers.
     Non-comment script lines never assign a model pin, default model, or model catalog,
     and contain no hardcoded model slugs (Grok's runtime `[model."$id"]` window tables
     read from `grok models` are variable keys and pass).
  3. Hard rule 2 (README facade): README has symmetric English/Chinese structure, matching
     capability bullet counts with no internal identifiers or debug measurements, line
     count does not grow past the facade budget, and all relative links resolve on disk.
"""
import pathlib
import re
import sys
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parents[1]
SKIP_DIRS = {".git", "target", "release", "__pycache__", ".baseline", ".arena", "Temp", "tmp"}

EN_BAN_LINE = "// NEVER write any model name explicitly into a coding tool's configuration."
ZH_BAN_LINE = "// 严禁把模型名字显式写到编程工具的配置里！"
ZH_BAN_SCRIPT = "严禁把模型名字显式写到编程工具的配置里"
EN_BAN_SCRIPT = "NEVER write any model name explicitly into a coding tool's configuration."

MODEL_ASSIGN_RE = re.compile(r"(?<![\w.])model\s*=\s*['\"]", re.I)
BANNED_KEY_RE = re.compile(r"(?:default_model|model_catalog_json)\s*=", re.I)
MODEL_SLUG_RE = re.compile(
    r"(?:\bgrok-\d+(?:\.\d+)?|\bclaude-(?:sonnet|opus|haiku|fable)-\d|\bgpt-\d+(?:\.\d+)?|\bdeepseek-(?:chat|reasoner|v\d))",
    re.I,
)

README_FORBIDDEN_IN_CAPABILITY = [
    "crates/", "internal/", ".rs:", ".go:", "fn ", "LineageArchive", "LastFlight",
    "cacheAgeFinal", "/__lineage", "/__logs/data", "/__recentflights",
]
DEBUG_STAT_RE = re.compile(r"(?:实测|measured)\s*\d+(?:\.\d+)?%")

README_MAX_LINES = 220  # Go facade at v2026.12.22.1 was 216 lines; CLAUDE.md forbids net growth.


def section_after(lines, heading, stop_prefix):
    try:
        start = next(i for i, l in enumerate(lines) if l.strip() == heading) + 1
    except StopIteration:
        return None
    out = []
    for line in lines[start:]:
        if line.startswith(stop_prefix):
            break
        out.append(line)
    return out


def subsection(lines, heading):
    return section_after(lines, heading, "### ")


def executable_lines(text, suffix):
    if suffix == ".ps1":
        text = re.sub(r"<#.*?#>", "", text, flags=re.S)
    out = []
    for raw in text.splitlines():
        s = raw.strip()
        if not s or s.startswith("#"):
            continue
        # Drop trailing shell/PowerShell comments introduced after whitespace.
        s = re.split(r"\s+#", s, maxsplit=1)[0]
        out.append(s)
    return out


def main():
    failures = []

    for p in sorted(ROOT.rglob("*")):
        rel = p.relative_to(ROOT)
        if any(part in SKIP_DIRS or part.startswith("target-") for part in rel.parts[:-1]):
            continue
        if p.is_file():
            if p.suffix == ".go":
                failures.append(f"pure-Rust tree: Go source file present: {rel.as_posix()}")
            if p.name in ("go.mod", "go.sum"):
                failures.append(f"pure-Rust tree: {p.name} present at {rel.as_posix()}")

    claude_md = (ROOT / "CLAUDE.md").read_text(encoding="utf-8-sig") if (ROOT / "CLAUDE.md").exists() else ""
    if not claude_md:
        failures.append("CLAUDE.md is missing at repository root")
    else:
        for needle in (
            "严禁把模型名字显式写到编程工具的配置里！",
            EN_BAN_SCRIPT,
            "README.md 是门面，不是开发文档。",
            '[model."<id>"]',
        ):
            if needle not in claude_md:
                failures.append(f"CLAUDE.md missing required rule text: {needle!r}")

    for tool in ("claude", "codex", "grok"):
        for ext in ("ps1", "sh"):
            rel = f"assets/scripts/{tool}-setup.{ext}"
            p = ROOT / rel
            if not p.exists():
                failures.append(f"missing setup script template: {rel}")
                continue
            data = p.read_bytes()
            if data.startswith(b"\xef\xbb\xbf"):
                failures.append(f"{rel}: must not start with UTF-8 BOM")
            text = data.decode("utf-8")
            if ZH_BAN_SCRIPT not in text or EN_BAN_SCRIPT not in text:
                failures.append(f"{rel}: missing verbatim model-name prohibition comment")
            if ext == "sh" and b"\r" in data:
                failures.append(f"{rel}: must use LF line endings (no CR bytes)")
            for s in executable_lines(text, f".{ext}"):
                if MODEL_ASSIGN_RE.search(s) or BANNED_KEY_RE.search(s) or MODEL_SLUG_RE.search(s):
                    failures.append(f"{rel}: suspicious model pin literal on executable line: {s[:120]!r}")

    for name in ("claude.rs", "codex.rs", "grok.rs", "scripts.rs", "lib.rs", "logview.rs"):
        p = ROOT / "crates" / "logview" / "src" / name
        if not p.exists():
            failures.append(f"missing logview source: crates/logview/src/{name}")
            continue
        txt = p.read_text(encoding="utf-8")
        if ZH_BAN_LINE not in txt or EN_BAN_LINE not in txt:
            failures.append(f"crates/logview/src/{name}: missing verbatim prohibition comment lines")

    page_html = ROOT / "assets" / "console" / "page.html"
    if page_html.exists():
        if ZH_BAN_SCRIPT not in page_html.read_text(encoding="utf-8"):
            failures.append("assets/console/page.html: missing ZH prohibition comment")
    else:
        failures.append("assets/console/page.html is missing")

    for doc in ("docs/usage.md", "docs/DESIGN.md", "docs/autostart-setup.md", "docs/windows-quickstart.md"):
        if not (ROOT / doc).exists():
            failures.append(f"missing canonical doc: {doc}")

    readme_p = ROOT / "README.md"
    if not readme_p.exists():
        failures.append("README.md is missing")
    else:
        raw_md = readme_p.read_text(encoding="utf-8-sig")
        lines = raw_md.splitlines()
        if len(lines) > README_MAX_LINES:
            failures.append(f"README.md has {len(lines)} lines (facade budget <= {README_MAX_LINES}; CLAUDE.md forbids net growth)")
        en_sec = section_after(lines, "## English", "## ")
        zh_sec = section_after(lines, "## 中文", "## ")
        if en_sec is None or zh_sec is None:
            failures.append("README.md must have both '## English' and '## 中文' top sections")
        else:
            en_h3 = [l for l in en_sec if l.startswith("### ")]
            zh_h3 = [l for l in zh_sec if l.startswith("### ")]
            if len(en_h3) != len(zh_h3):
                failures.append(f"README.md section symmetry: {len(en_h3)} English h3 headings vs {len(zh_h3)} Chinese h3 headings")

            en_bullets = [l for l in (subsection(en_sec, "### What you get") or []) if l.startswith("- ")]
            zh_bullets = [l for l in (subsection(zh_sec, "### 能做什么") or []) if l.startswith("- ")]
            if not en_bullets or len(en_bullets) != len(zh_bullets):
                failures.append(f"README capability bullets must be symmetric: en={len(en_bullets)} zh={len(zh_bullets)}")
            for b in en_bullets + zh_bullets:
                if any(tok in b for tok in README_FORBIDDEN_IN_CAPABILITY) or DEBUG_STAT_RE.search(b):
                    failures.append(f"README capability bullet contains internal/debug detail (belongs in docs/, per CLAUDE.md): {b[:90]}")

        for m in re.finditer(r"\]\(([^)\s]+)(?:\s+\"[^\"]*\")?\)", raw_md):
            target = m.group(1).strip("<>")
            if target.startswith(("http://", "https://", "#", "mailto:")):
                continue
            target_path = urllib.parse.unquote(target.split("#", 1)[0])
            if not target_path:
                continue
            if not (ROOT / target_path).exists():
                failures.append(f"README.md relative link target missing on disk: {target}")

    if failures:
        print(f"REPO RULES FAIL ({len(failures)} issue(s)):", file=sys.stderr)
        for f in failures[:100]:
            print(f"  - {f}", file=sys.stderr)
        return 1

    print("REPO RULES PASS (pure Rust, model-name prohibition intact, README facade symmetric and linked)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
