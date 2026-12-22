# Proxy429 Rust port: framing and definition of done

## Goal

Reimplement the Proxy429 project (`D:\SynologyDrive\LIFE\InProgress\260919老婆机会\proxy429开源`, Go, HEAD `5393383`) in Rust inside `D:\SVN_Cursor\Proxy429-Rust`, with test cases for every feature so none are missed or forgotten.

## Falsifiable definition of done (Phase A predicate)

The port is done when all of these hold on the real artifacts:

1. `cargo build --release` builds the binaries (`proxy429`, `docgen`, `mock429`) on Windows MSVC without errors, and `cargo clippy --workspace --all-targets` reports no unaddressed compile-blocking errors.
2. `python tools/coverage/verify_completeness.py --run-tests` exits 0. That command verifies:
   - all pinned asset files under `assets/` match their exact source SHA256 hashes;
   - all 572 Go top-level tests (plus their 309 observed subtests accounted for inside their parent tests or mapped explicitly) have mapped, existing Rust tests;
   - all 88 config keys and all 35 HTTP endpoints have mapped, existing Rust tests;
   - `cargo test --workspace` passes every test with exit 0.
3. No manifest entry stays `pending`. Any Go test that is environment-gated/skipped in Go gets an explicit documented Rust equivalent or a `verified_skip` with a concrete reason (only allowed for tests Go itself skips in baseline, never for convenience).
4. Behavioral fidelity spot-checked against the real running Go binary and the real running Rust binary on localhost: same HTTP status codes, headers, response JSON structures, SSE event sequences, retry/keepalive behavior, and web console payloads for representative scenarios of each major subsystem.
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
