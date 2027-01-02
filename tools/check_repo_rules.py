#!/usr/bin/env python3
"""Offline gate for the pure-Rust tree, model-name prohibition rules, and README facade rules."""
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

MODEL_ASSIGN_RE = re.compile(
    r"(?:"
    r"(?<![\w.])model\s*=\s*['\"]"
    r"|(?:^|[\s{;])model\s*=\s*"
    r"|(?:^|[\s\"'(])default\s*=\s*['\"]"
    r"|\b(?:ANTHROPIC_MODEL|DEFAULT_MODEL|CLAUDE_CODE_SUBAGENT_MODEL)\b\s*=\s*['\"]"
    r")",
    re.I,
)
BANNED_KEY_RE = re.compile(r"(?:default_model|model_catalog_json)\s*=", re.I)
MODEL_SLUG_RE = re.compile(
    r"(?:\bgrok-\d+(?:\.\d+)?|\bclaude-(?:\d|sonnet|opus|haiku|fable)|\bgpt-\d+(?:\.\d+)?|\bdeepseek-|\bgemini-|\bkimi-|\bqwen-|\bglm-|\bfable\b)",
    re.I,
)
BANNED_KEY_JSON_RE = re.compile(r"""["'](?:default_model|model_catalog_json)["']\s*:""", re.I)
MODEL_JSON_PIN_RE = re.compile(r"""["']model["']\s*:\s*["'][^"']+["']""", re.I)
WEB_SEARCH_MODEL_RE = re.compile(r"""\bweb_search\s*=\s*['"](?!live['"])[^'"]+['"]""", re.I)
MODEL_ENV_WRITE_RES = (
    re.compile(r"\bexport\s+ANTHROPIC_MODEL\s*=", re.I),
    re.compile(r"\$env:ANTHROPIC_MODEL\s*=", re.I),
    re.compile(r'''SetEnvironmentVariable\(\s*['"]ANTHROPIC_MODEL['"]\s*,(?!\s*\$null\b)''', re.I),
    re.compile(r"(?<![\w$])ANTHROPIC_MODEL=(?!=)", re.I),
)


def script_code_violation(line):
    return (
        MODEL_ASSIGN_RE.search(line)
        or BANNED_KEY_RE.search(line)
        or BANNED_KEY_JSON_RE.search(line)
        or MODEL_JSON_PIN_RE.search(line)
        or WEB_SEARCH_MODEL_RE.search(line)
        or MODEL_SLUG_RE.search(line)
        or any(rx.search(line) for rx in MODEL_ENV_WRITE_RES)
    )

README_FORBIDDEN_IN_CAPABILITY = [
    "crates/", "internal/", ".rs:", ".go:", "fn ", "LineageArchive", "LastFlight",
    "cacheAgeFinal", "/__lineage", "/__logs/data", "/__recentflights", "output_config",
    "hijackRisk", "lazyApply",
]
DEBUG_STAT_RE = re.compile(r"(?:实测|measured)\s*\d+(?:\.\d+)?%|\d+(?:\.\d+)?%\s*(?:→|->)\s*\d+(?:\.\d+)?%")

README_MAX_LINES = 216


def strip_comment(s):
    in_sq = False
    in_dq = False
    i = 0
    n = len(s)
    while i < n:
        ch = s[i]
        if in_sq:
            if ch == "'":
                in_sq = False
        elif in_dq:
            if ch == "\\" and i + 1 < n:
                i += 2
                continue
            if ch == "`" and i + 1 < n and s[i + 1] == '"':
                i += 2
                continue
            if ch == '"':
                in_dq = False
        else:
            if ch == "'":
                in_sq = True
            elif ch == '"':
                in_dq = True
            elif ch == "#" and (i == 0 or s[i - 1].isspace()):
                return s[:i].rstrip()
        i += 1
    return s


def executable_lines(text, suffix):
    if suffix == ".ps1":
        text = re.sub(r"<#.*?#>", "", text, flags=re.S)
    out = []
    for raw in text.splitlines():
        s = strip_comment(raw).strip()
        if s:
            out.append(s)
    return out


def rs_code_lines(text):
    out = []
    for raw in text.splitlines():
        s = raw.strip()
        if not s or s.startswith("//"):
            continue
        cut = strip_comment(s).strip()
        if cut:
            out.append(cut)
    return out


def github_anchor(heading):
    s = heading.strip().lower()
    s = "".join(ch for ch in s if ch.isalnum() or ch in " -_")
    return s.replace(" ", "-")


def self_check():
    bad_cases = (
        ('$x = "a # b"; model = "gpt-5"', ".ps1"),
        ("model = 'claude-3-5-sonnet' # pin", ".sh"),
        ("model='claude-3-5-sonnet'", ".sh"),
        ("default = 'gemini-2.5-pro'", ".ps1"),
        ('web_search = "gemini-2.5-pro"', ".ps1"),
        ('ANTHROPIC_MODEL="gemini-2.5-pro"', ".sh"),
        ('DEFAULT_MODEL="claude-sonnet-4"', ".ps1"),
        ("model_catalog_json = 'x.json'", ".sh"),
        ("default_model = 'x'", ".sh"),
        ("$s = 'it''s # ok'; deepseek-r1", ".ps1"),
    )
    for text, ext in bad_cases:
        lines = executable_lines(text, ext)
        assert len(lines) == 1, f"self_check line split failed: {text!r} -> {lines!r}"
        s = lines[0]
        hit = script_code_violation(s)
        assert hit, f"self_check failed to detect: {text!r}"
    extra_bad = (
        ("export ANTHROPIC_MODEL=$m", ".sh"),
        ("$env:ANTHROPIC_MODEL = $m", ".ps1"),
        ("[Environment]::SetEnvironmentVariable('ANTHROPIC_MODEL', 'some-model', 'User')", ".ps1"),
        ('web_search = "fable"', ".sh"),
        ('web_search = "glm-4.7"', ".ps1"),
        ("ANTHROPIC_MODEL=$pin", ".sh"),
        ('{"model": "qwen-max"}', ".sh"),
        ('{"model_catalog_json": "models.json"}', ".sh"),
    )
    for text, ext in extra_bad:
        lines = executable_lines(text, ext)
        assert len(lines) == 1, f"extra_bad line split failed: {text!r} -> {lines!r}"
        assert script_code_violation(lines[0]), f"self_check missed blind-spot pin: {text!r}"
    assert MODEL_SLUG_RE.search('# human-readable ("  * grok-4.6 (default)")'), "comment model literal must be caught"
    clean = executable_lines(
        'foo bar # model = "gpt-5"\n# model = "gpt-5"\n$KEEP_MODEL = \'__keep__\'\nweb_search = "live"\n'
        "[Environment]::SetEnvironmentVariable('ANTHROPIC_MODEL', $null, 'User')\n",
        ".ps1",
    )
    for s in clean:
        assert not script_code_violation(s), f"false positive: {s!r}"
    assert not MODEL_SLUG_RE.search("grok-setup.ps1")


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


def main():
    self_check()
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
            "每次收到需求后，必须先复述下游无感红线，再开始处理需求。",
            "每次都要先复述，再做。",
            "这个代理对下游绝对无感：一切魔改只发生在代理到上游一侧，下游从返回体和动作上看不出代理改过它的请求，最多只觉得模型不听话。",
            "Downstream must never be able to tell from the response body or transport behavior that the proxy rewrote the request; at most it may conclude that the model itself disobeyed.",
        ):
            if needle not in claude_md:
                failures.append(f"CLAUDE.md missing required rule text: {needle!r}")
        for needle in (
            "掩盖「上游真实结果」（真实报错、真实截断）= 严禁做",
            "`reasoning` 回显客户端原始值（`echo_client_original`）",
            "禁止硬编码成 `overloaded_error`",
            "窄契约例外绝不外溢",
            "历史迁移档案绝不当现行规格",
            "只抹模型名痕迹，不动错误本质",
            "显式开启 `noBullshitOnEmptyStandaloneSearch` 的空搜守卫豁免",
            'incomplete_details.reason == "max_output_tokens"',
            "不在思考剥离后的 usage 里硬编码 `reasoning_tokens: 0`",
            "最小非空占位豁免",
            "原生非流式收集器（`collect_stream_to_json_impl`",
            "`.` 在句末视为边界",
            "骨架不写最终 `usage`",
        ):
            if needle not in claude_md:
                failures.append(f"CLAUDE.md missing downstream-invisibility boundary text: {needle!r}")
        for forbidden in (
            "优先级高于「把上游错误或截断原样如实转给下游」",
            "截断漏给下游",
        ):
            if forbidden in claude_md:
                failures.append(
                    f"CLAUDE.md contains ambiguous phrase that can be misread as licensing fake errors/truncation: {forbidden!r}"
                )
    agents_md_p = ROOT / "AGENTS.md"
    agents_md = agents_md_p.read_text(encoding="utf-8-sig") if agents_md_p.exists() else ""
    if not agents_md:
        failures.append("AGENTS.md is missing at repository root (must point agents to CLAUDE.md red lines)")
    else:
        for needle in (
            "CLAUDE.md",
            "这个代理对下游绝对无感：一切魔改只发生在代理到上游一侧，下游从返回体和动作上看不出代理改过它的请求，最多只觉得模型不听话。",
            "每次收到需求必须先复述红线",
            "NEVER write any model name explicitly into a coding tool's configuration",
        ):
            if needle not in agents_md:
                failures.append(f"AGENTS.md missing required red-line marker: {needle!r}")

    porting_root = ROOT / "docs" / "porting"
    if porting_root.is_dir():
        porting_md_files = sorted(porting_root.rglob("*.md"))
        banner_needle = "HISTORICAL PORTING ARCHIVE — DO NOT IMPLEMENT FROM THIS FILE"
        banner_priority_line = (
            "> Current authoritative rules (higher priority than everything in `docs/porting/`):"
        )
        for p in porting_md_files:
            txt = p.read_text(encoding="utf-8")
            rel = p.relative_to(ROOT).as_posix()
            if banner_needle not in txt or banner_priority_line not in txt:
                failures.append(
                    f"{rel}: historical porting markdown must keep the non-authoritative archive banner and current-precedence block"
                )

        banned_porting_instructions = (
            "ctrl.set_reasoning_effort(&level)` (internally no-op",
            "ctrl.clear_reasoning_effort()` (and sync into local `tw`",
            "+ base64 URL_SAFE_NO_PAD(to_go_vec(block, true)",
            "if `!headers_sent && !convert_to_stream` start keepalive (send `Head(200, text/event-stream`",
            "# Proxy429 Rust architecture (authoritative)",
            "are binding on every worker",
            "This file is the standing recipe for workers",
            "keep it UN-ignored there",
            "Src Bugs Found",
            "so `tw` must clear its local override",
            "to HTTP 502 plain text",
            "(do not regenerate or edit it)",
            '{"error":{"type":typ,"message":msg}}',
            '{"error":{"message":"only POST is supported","type":"invalid_request_error"}}',
            "exact Go `writeResponsesError` JSON body",
            "`finish`/`finishBuffered` exactly",
            "binding — replaces Go",
            "Do NOT edit `src/` (frozen, shared)",
            "sort all 281 pairs by descending byte length",
            "receives clean message_start JSON/SSE",
            "streams back to the client untouched",
            "overrides low -> max on created and completed",
        )
        for p in porting_md_files:
            txt = p.read_text(encoding="utf-8")
            rel = p.relative_to(ROOT).as_posix()
            for banned_contract in banned_porting_instructions:
                if banned_contract in txt:
                    failures.append(
                        f"{rel}: contains red-line-violating or non-authoritative meta-instruction {banned_contract!r}; remove it (banners may only explain red lines as FORBIDDEN)"
                    )

        porting_readme = (porting_root / "README.md").read_text(encoding="utf-8") if (porting_root / "README.md").exists() else ""
        for needle in ("Precedence on any disagreement", "never oracles", "resp_p429", '"created_at":0'):
            if needle not in porting_readme:
                failures.append(f"docs/porting/README.md missing non-normative precedence/oracle warning: {needle!r}")
        ev_readme_p = porting_root / "evidence" / "README.md"
        ev_readme = ev_readme_p.read_text(encoding="utf-8") if ev_readme_p.exists() else ""
        for needle in ("resp_p429", "round2-guarded-down-recording.txt", "never"):
            if needle not in ev_readme:
                failures.append(f"docs/porting/evidence/README.md missing raw-capture non-oracle warning: {needle!r}")
        c00 = porting_root / "contracts" / "00-common.md"
        if c00.exists() and "NON-BINDING" not in c00.read_text(encoding="utf-8"):
            failures.append("docs/porting/contracts/00-common.md must explicitly label itself NON-BINDING on current main")

    for crate_name in ("proxy", "translate"):
        src_dir = ROOT / "crates" / crate_name / "src"
        if not src_dir.is_dir():
            continue
        for rs_file in sorted(src_dir.rglob("*.rs")):
            txt = rs_file.read_text(encoding="utf-8")
            rel = rs_file.relative_to(ROOT).as_posix()
            for bad in (
                "ctrl.set_reasoning_effort(",
                "ctrl.clear_reasoning_effort(",
                '_guard")',
                "upstream stream error after retries",
                "upstream timeout/error:",
                "upstream stream interrupted after retries",
                '"created_at":0',
                '"created_at": 0',
                'format!("{CHAT_COMPLETION_ID_PREFIX}{id}")',
                'format!("resp_{id}")',
                'format!("{}_msg_{}", self.response_id',
                'format!("{response_id}_msg_{}"',
                'format!("fc_{call_id}")',
                'format!("ctc_{call_id}")',
                "call_{trimmed_id}_{seq}",
                'format!("rs_{}_{}", self.response_id',
            ):
                if bad in txt:
                    failures.append(f"{rel}: forbidden red-line-violating literal/instruction {bad!r} in production source tree")
            if re.search(r'write_(?:responses|chat)_error\(\s*502\s*,\s*"api_error"\s*,\s*&e\.to_string\(\)\s*\)', txt):
                failures.append(f"{rel}: proxy-generated 502 api_error must never pass raw e.to_string() into downstream error.message")

    handler_rs_p = ROOT / "crates" / "proxy" / "src" / "handler.rs"
    if handler_rs_p.exists() and not re.search(r"convert_to_stream\s*\|\|\s*\(!client_stream_requested\s*&&\s*f\.translated\(\)\.is_empty\(\)", handler_rs_p.read_text(encoding="utf-8")):
        failures.append("crates/proxy/src/handler.rs must collect upstream SSE into non-stream JSON for non-streaming clients (never forward text/event-stream to stream:false)")

    # Downstream-invisibility invariants (clean OpenAI-lane IDs, error model-slug trace removal, non-200
    # model write-back, guard early release & non-stream JSON, 口径 3 / 口径 4 usage & echo rules).
    for rel, needles in (
        ("crates/translate/src/util.rs", ("clean_openai_hex_id", "clean_call_id", "clean_chat_completion_id", "clean_response_id")),
        ("crates/translate/src/responses.rs", ("build_responses_usage_with_strip", "clean_response_id", "is_incomplete_max_output_tokens_map")),
        ("crates/translate/src/chat_stream.rs", ("build_chat_usage_with_strip", "clean_chat_completion_id")),
        ("crates/translate/src/responses_stream.rs", ("completed_item_events", "build_responses_usage_with_strip", "is_incomplete_max_output_tokens_map")),
        ("crates/proxy/src/request.rs", ("replace_model_slugs_in_text", "sanitize_error_json_bytes", "is_incomplete_max_output_tokens_bytes", "let left_ok", "let right_ok")),
        ("crates/proxy/src/forward.rs", ("filter_downstream_response_headers", "sanitize_sse_error_lines", "need_non200_json_sanitize", "should_release_stream_now", "inband_err", "extract_responses_failed_pair")),
        ("crates/proxy/src/search_guard.rs", ("should_release_stream_now", "stream_released")),
        ("crates/proxy/src/handler.rs", ("sanitize_error_model_message", "completed_item_events", 'created_resp.remove("usage")', "upstream returned an invalid response body", "!client_stream_requested && f.responses_raw() && !downstream_tapped")),
    ):
        p = ROOT / rel
        txt = p.read_text(encoding="utf-8") if p.exists() else ""
        for needle in needles:
            if needle not in txt:
                failures.append(f"{rel}: missing required downstream-invisibility implementation needle {needle!r}")
    if handler_rs_p.exists():
        htxt = handler_rs_p.read_text(encoding="utf-8")
        if "!f.with_inner(|i| i.search_guard_armed)" in htxt:
            failures.append("handler.rs: native non-stream guard-armed SSE lanes must use the non-stream collector (never raw SSE to non-stream clients)")
        if "tx.send(DownMsg::Head(200, h)).await" in htxt:
            failures.append("handler.rs: collector must send real upstream status in DownMsg::Head, never hardcoded 200")

    expected_scripts = {f"{tool}-setup.{ext}" for tool in ("claude", "codex", "grok") for ext in ("ps1", "sh")}
    scripts_dir = ROOT / "assets" / "scripts"
    actual_scripts = {p.name for p in scripts_dir.glob("*") if p.suffix in (".ps1", ".sh")} if scripts_dir.exists() else set()
    for extra in sorted(actual_scripts - expected_scripts):
        failures.append(f"unexpected extra setup script template in assets/scripts: {extra}")
    for fname in sorted(expected_scripts):
        ext = fname.rsplit(".", 1)[1]
        rel = f"assets/scripts/{fname}"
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
            if script_code_violation(s):
                failures.append(f"{rel}: suspicious model pin literal on executable line: {s[:120]!r}")
        for ln, raw_line in enumerate(text.splitlines(), 1):
            if MODEL_SLUG_RE.search(raw_line):
                failures.append(f"{rel}:{ln}: model name literal in script text/comments violates 'No model name literal may live in the script': {raw_line.strip()[:100]!r}")

    for name in ("claude.rs", "codex.rs", "grok.rs", "scripts.rs", "lib.rs", "logview.rs"):
        p = ROOT / "crates" / "logview" / "src" / name
        if not p.exists():
            failures.append(f"missing logview source: crates/logview/src/{name}")
            continue
        txt = p.read_text(encoding="utf-8")
        if ZH_BAN_LINE not in txt or EN_BAN_LINE not in txt:
            failures.append(f"crates/logview/src/{name}: missing verbatim prohibition comment lines")
        for line in rs_code_lines(txt):
            if BANNED_KEY_RE.search(line) or MODEL_SLUG_RE.search(line):
                failures.append(f"crates/logview/src/{name}: model slug or catalog key on code line: {line[:120]!r}")

    # All other logview sources are also scanned for script model-pin generation patterns.
    # doc_generated.rs is excluded here because it embeds the operator HTML guide (which contains
    # legitimate proxy `routes` config examples such as {"pattern": "*", "model": "..."}) and is
    # byte-synced to the canonical doc fragments by docgen.
    for p in sorted((ROOT / "crates" / "logview" / "src").glob("*.rs")):
        if p.name == "doc_generated.rs":
            continue
        txt = p.read_text(encoding="utf-8")
        for line in rs_code_lines(txt):
            if script_code_violation(line) and not MODEL_ASSIGN_RE.search(line):
                failures.append(f"crates/logview/src/{p.name}: model pin/slug literal on code line: {line[:120]!r}")

    for test_rs in sorted((ROOT / "crates").rglob("*.rs")):
        rel_t = test_rs.relative_to(ROOT).as_posix()
        if "/target" in rel_t or rel_t.startswith("target"):
            continue
        if "_blocked" in test_rs.name:
            failures.append(f"forbidden _blocked test target/file on main: {rel_t}")
        if "tests" in test_rs.relative_to(ROOT).parts or rel_t.endswith(".rs"):
            ttxt = test_rs.read_text(encoding="utf-8", errors="replace")
            if "#[ignore]" in ttxt or "#[ignore =" in ttxt:
                failures.append(f"ignored Rust test is forbidden by red-line rules: {rel_t}")

    page_html = ROOT / "assets" / "console" / "page.html"
    if page_html.exists():
        ph_txt = page_html.read_text(encoding="utf-8")
        if ZH_BAN_SCRIPT not in ph_txt or EN_BAN_SCRIPT not in ph_txt:
            failures.append("assets/console/page.html: missing verbatim ZH/EN prohibition comment")
        if "model=" in ph_txt:
            failures.append("assets/console/page.html: model= query parameter construction is forbidden in setup commands")
    else:
        failures.append("assets/console/page.html is missing")

    for doc in ("docs/usage.md", "docs/DESIGN.md", "docs/autostart-setup.md", "docs/windows-quickstart.md"):
        if not (ROOT / doc).exists():
            failures.append(f"missing canonical doc: {doc}")
    dev_md_p = ROOT / "docs" / "development.md"
    if dev_md_p.exists() and "--allow-legacy-diff" not in dev_md_p.read_text(encoding="utf-8"):
        failures.append("docs/development.md must document diff_harness.py --allow-legacy-diff and target red-line checks")
    diff_py = ROOT / "tools" / "differential" / "diff_harness.py"
    if diff_py.exists():
        diff_txt = diff_py.read_text(encoding="utf-8")
        for needle in ("--allow-legacy-diff", "target_redline_violations", "check_step_redline", "redline_control_pass"):
            if needle not in diff_txt:
                failures.append(f"tools/differential/diff_harness.py missing red-line guard: {needle!r}")

    readme_p = ROOT / "README.md"
    if not readme_p.exists():
        failures.append("README.md is missing")
    else:
        raw_md = readme_p.read_text(encoding="utf-8-sig")
        lines = raw_md.splitlines()
        if len(lines) > README_MAX_LINES:
            failures.append(f"README.md has {len(lines)} lines (exceeds fixed facade ceiling of {README_MAX_LINES} lines)")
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
            anchor = target.split("#", 1)[1] if "#" in target else ""
            resolved = ROOT / target_path if target_path else readme_p
            if target_path and not resolved.exists():
                failures.append(f"README.md relative link target missing on disk: {target}")
            elif anchor and resolved.exists() and resolved.suffix.lower() == ".md":
                heads = [github_anchor(l.lstrip("#").strip()) for l in resolved.read_text(encoding="utf-8-sig").splitlines() if l.startswith("#")]
                if anchor not in heads:
                    failures.append(f"README.md link anchor #{anchor} not found in {target_path}")

    if failures:
        print(f"REPO RULES FAIL ({len(failures)} issue(s)):", file=sys.stderr)
        for f in failures[:100]:
            print(f"  - {f}", file=sys.stderr)
        return 1

    print("REPO RULES PASS (pure Rust, model-name prohibition intact, README facade symmetric and linked)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
