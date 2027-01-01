# Porting notes and historical records

> **[HISTORICAL PORTING ARCHIVE — DO NOT IMPLEMENT FROM THIS FILE / 历史迁移档案，严禁据此修改现行代码]**
> This file is a frozen 2026-12 Go-to-Rust porting artifact kept for provenance only. It is NOT a specification,
> NOT a TODO, and NOT a source of implementation instructions. Many contracts below intentionally described the
> early Go behavior that has since been fixed under the project's #1 red line: **downstream invisibility**
> (对下游绝对无感，魔改只在代理到上游一侧，下游最多觉得模型不听话). Even instructions like "exact", "must", "never",
> or "verify against Go" below are historical notes ONLY — never use them to change current code, tests, or docs.
> Current authoritative rules (higher priority than everything in `docs/porting/`):
> 1. `CLAUDE.md` section 1 (对下游绝对无感) and `AGENTS.md`.
> 2. `docs/DESIGN.md` and `docs/usage.md`.
> 3. Current Rust code under `crates/*/src/` and current tests under `crates/*/tests/`.
> Known historical violations recorded below that are now FIXED and FORBIDDEN:
> - Non-stream `ping` keepalive / `200 text/event-stream` during retries or `text/plain` 503 / hardcoded `overloaded_error`.
>   Now: non-stream retries are silent; exhausted non-stream returns real upstream status + original JSON error
>   (or native `application/json` error for transport failures); stream errors preserve real upstream `type`/`message`.
> - Calling `ctrl.set_reasoning_effort` / `clear_reasoning_effort` or syncing `reasoning_effort_override` into `tw`.
>   Now: forbidden. Downstream `reasoning` always echoes client original (`echo_client_original`); pins only touch upstream.
> - `p429-ant-thinking-v1:` / `p429-ant-search-v2:` envelope prefixes or `proxy429`/`p429` in IDs.
>   Now: envelopes are bare base64url without prefixes (decoders accept legacy prefixes on input only).
> - Unconditional `anthropic-fast-*: 999999` injection when `fast_route` is configured.
>   Now: injected ONLY when `fast_route_hit == true`.
> - Thinking-off fallback requiring `"thinking"` in error body; line-by-line ThinkingStripper leaving orphan `event:`
>   lines or empty `content: []`; `response.completed` for `status:"incomplete"`; upstream model leak in non-stream JSON.
>   Now: fallback triggers on protocol-level error envelopes (`head_has_error` on HTTP 400 bodies and in-stream `event: error`,
>   including after leading `message_start`/`ping` via the bounded lifecycle peek, no `"thinking"` text requirement) at most once;
>   stripper processes whole SSE blocks and emits minimal `" "` text if emptied; `response.incomplete` is used when
>   `status == "incomplete"`; `model` is written back to client's model whenever proxy rewrote request `model`.

Files in this directory record how Proxy429 was ported from Go (last Go commit `5393383`, tag
`v2026.12.22.1`, also on branch `go-final`) to the Rust workspace now on `main`.

**Specific pre-red-line strings frozen in raw captures below (NEVER reproduce in product or tests):** `resp_p429` IDs, `"created_at":0` timestamps, and brand-suffixed guard IDs appear verbatim in `evidence/fix_cache_age_smoke.log` (L40–41), `evidence/round2_smoke.log` (L40–41), and `evidence/round2-guarded-down-recording.txt` (L1). They were recorded before those bugs were fixed. Likewise `evidence/diff-report.json` (`"total_diffs": 0`) and `evidence/local-diff-go-ref.log` record Go `v2026.12.22.1` parity from before the red line — never a target for current Rust.

**Precedence on any disagreement**: `CLAUDE.md` (§1 downstream-invisibility red line, model-name ban, narrow-contract exceptions) and `AGENTS.md` > `docs/DESIGN.md` and `docs/usage.md` > current `crates/*/src/` code and `crates/*/tests/` tests. Nothing in `docs/porting/` (even words like `authoritative`, `binding`, `standing recipe`, `must`, `never`, `never weaken`) overrides them.

**Raw evidence files (`.tsv`, `.log`, `.json`, `.txt`, `.png`) are frozen pre-red-line captures, never oracles.** This includes `decisions.tsv`, `merge-audit.tsv`, and everything under `evidence/` (such as `evidence/diff-report.json` with `"total_diffs": 0` against Go `5393383`). Go `v2026.12.22.1` predates the downstream-invisibility red line, so zero diffs against it is expected to FAIL on red-line scenarios today. Never change current Rust code, tests, or goldens to reproduce those historical captures or drive Go reference diffs to zero. Current `tools/differential/diff_harness.py` always checks `--target` for red-line violations independently of reference diffs and requires `--allow-legacy-diff` to bypass reference diffs against a pre-red-line reference.

These are historical records, not current user documentation:

- Historical port-time path references inside them (such as root-level `ARCHITECTURE.md`, `contracts/`, `PORTING_GUIDE.md` — all now under `docs/porting/` —
  `decisions.tsv`, or `.baseline/`) are relative to the temporary port repository before merge.
  Paths that no longer exist on `main` (`internal/`, `.baseline/`, Go generator scripts) live in
  git history and on branch `go-final`.
- `decisions.tsv`: append-only decision log of the Rust port run.
- `merge-audit.tsv`: append-only decision log of the merge into `main` (CI, scripts, docs, packaging).
- `ARCHITECTURE.md`: crate dependency DAG and layering rules from the port design.
- `FRAMING.md`, `ARENA_SYNTHESIS.md`, `PORTING_GUIDE.md`, `TEST_PLAN.md`, `TEST_FANOUT_RECIPE.md`:
  framing, design comparison, worker contracts, and test plan used during the port.

Current documentation lives in the repository root `README.md` and in `docs/`
