# Proxy429 Rust port: framing and definition of done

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

## Goal

Reimplement the Proxy429 project (`D:\SynologyDrive\LIFE\InProgress\260919老婆机会\proxy429开源`, Go, HEAD `5393383`) in Rust inside `<rust-workspace>`, with test cases for every feature so none are missed or forgotten.

## Falsifiable definition of done (Phase A predicate)

The port is done when all of these hold on the real artifacts:

1. `cargo build --release` builds the binaries (`proxy429`, `docgen`, `mock429`) on Windows MSVC without errors, and `cargo clippy --workspace --all-targets` reports no unaddressed compile-blocking errors.
2. `python tools/coverage/verify_completeness.py --run-tests` exits 0. That command verifies:
   - all pinned asset files under `assets/` match their exact source SHA256 hashes;
   - all 572 Go top-level tests (plus their 309 observed subtests accounted for inside their parent tests or mapped explicitly) have mapped, existing Rust tests;
   - all 88 config keys and all 35 HTTP endpoints have mapped, existing Rust tests;
   - `cargo test --workspace` passes every test with exit 0.
3. No manifest entry stays `pending`. Any Go test that is environment-gated/skipped in Go gets an explicit documented Rust equivalent or a `verified_skip` with a concrete reason (only allowed for tests Go itself skips in baseline, never for convenience).
4. (Historical porting predicate — superseded on `main`) During the initial port, behavior was spot-checked against Go on localhost. On current `main`, Go `v2026.12.22.1` parity is explicitly OVERRIDDEN wherever Go violated `CLAUDE.md` §1 downstream invisibility (non-stream retries, error types/messages, `reasoning` echo, `model` write-back, envelope prefixes, `fast` headers, token-cap removal, timestamps/IDs). Use `tools/differential/diff_harness.py` with `--allow-legacy-diff` and treat `target_redline_violations` as the binding invariant.
5. Hard rule from `SOURCE-CLAUDE.md` holds: setup scripts and console-generated setup endpoints never write any model name into coding-tool config; `.ps1` and `.sh` variants remain functionally identical (verified by their ported test suites).

## Scope and effort quantification

- Reference Go baseline: `go test ./...` passes all 8 packages (exit 0), 572 top-level tests + 309 subtests = 881 runs.
- Production Go: ~21,600 lines across 55 files in 8 internal packages plus `cmd/proxy429`, `tools/docgen`, `test/mock_429.go`.
- Test Go: ~26,800 lines across 84 test files.
- Non-Go assets: web console master HTML (156.7 KB), Chinese/English doc bodies (84.7 KB / 92.1 KB), 279-pair English copy table (52.5 KB), 6 PowerShell/bash setup scripts, example config, console HTML doc fragments, docs. Extracted byte-identical into `assets/`.
- Observed Go test structure: 0 `t.Parallel()`, 200 `httptest.NewServer` call sites, 42 `t.TempDir()` calls. Go tests mutate package globals sequentially per package process, so Rust tests must isolate state per instance to run safely in parallel under `cargo test`.

## Rigor level

High rigor: this is a full-program language port whose main contract is behavioral equivalence and completeness of tests. Gates are executable scripts and test suites, never self-reports. Every phase lands behind `cargo test` on the affected crates and a git commit.

## Workflow phases

1. Frame + baseline + asset extraction (done).
2. Architecture arena (`architect` + `arena`): two competing Rust designs, picker rubric scoring, synthesis into `ARCHITECTURE.md` and `crates/` API contracts. Cross-vendor judge skipped (Grok Build `Task` only exposes `grok-4.6` and `grok-4.5`).
3. Workspace scaffold: Cargo workspace crates along the Go package DAG, locked dependencies, per-crate Cargo.tomls written up front by parent so parallel workers never edit shared Cargo files, coverage gate wired.
4. Wave 1 (parallel, disjoint crate directories): Layer-0 crates `jsonutil`, `platform`, `config` with their ported unit tests and golden fixtures from Go (`docgen` implemented in Wave 0 by parent).
5. Wave 2 (parallel, disjoint crates): `translate` (Responses/Chat/DSML/thinking/search/tools/streaming + unit tests) and `recorder` (deps only `pipeline` and `jsonutil` in the crate DAG; flight/stats/sse_stats/lineage/heat/cacheobs/logring + unit tests). `translate` may be split into parallel module owners with disjoint `src/` files, disjoint test files, and disjoint `tools/coverage/maps/translate_*.json` fragment IDs.
6. Wave 3: `logview` (deps `pipeline`, `jsonutil`, `config`, `platform`, `recorder` — no dependency on `translate`; all `/__*` handlers, config CRUD, scripts baking, console data/status/flight/lineage endpoints + tests) and independent pure parts of `proxy` if scheduled ahead (pure body analysis/classifier/title/compaction helpers, icon generation, `search_guard.go` pure logic) on disjoint files.
7. Wave 4: `proxy` pipeline (`handler.go`, `forward.go`, retry/backoff/keepalive, dynamic Responses listener, `main.go` wiring, tray + startup) and all 295 Go `proxy` package tests (ported on per-instance state so they run in parallel), plus `proxy429` binary wiring and smoke tests (`test/smoke/smoke.sh` LF runnable via MSYS `sh.exe`).
8. Phase E verification: completeness gate (`python tools/coverage/verify_completeness.py --run-tests` exit 0, zero pending), clippy, release build (`build.ps1` / `build.sh`), real-binary differential smoke checks, no-comments pass, audit-trail cross-model review, final report.
