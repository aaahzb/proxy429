# Master test plan and coverage mapping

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

Every entry in `tools/coverage/manifest.json` must map to compiled, passing Rust tests before the port is declared complete. `tools/coverage/verify_completeness.py` is the executable gate.

## Coverage accounting

| Layer | Source | Count | Where verified |
|---|---|---|---|
| Go top-level tests | `tools/coverage/go_test_inventory.json` (`packages[*].tests`) | **572** | Per-crate `manifest.merged.json` entries with `status: "verified"` and non-empty `rust_tests` that exist in `cargo test --workspace -- --list` |
| Go subtests (`t.Run`) observed in baseline `go test -json` | `go_test_inventory.json` (`packages[*].subtests`) | **309** | Mapped per subtest name in the parent test's `subtest_map` to existing Rust test(s). Subtests skipped dynamically inside a Go loop (table cases) that did not appear under `run` in `go test -json` are still covered because porting each table drives all loop cases. |
| Config keys | `config-key::*` | **88** (original manifest count; `noMaxTokenCap` was added later and is tested in existing config/red-line tests — do NOT add `config-key::noMaxTokenCap` to `maps/` because `merge_maps.py` only allows IDs present in `manifest.json` and `ownership.json`) | `config-key::*` mapped in `tools/coverage/maps/config.json` to Rust tests that load/exercise that exact key (including camelCase and snake_case tags, lazyApply/presence behavior, enum validation, effective values). |
| HTTP endpoints | `endpoint::<METHOD> <path>` | **35** | Mapped to e2e or handler tests exercising real status/headers/body behavior over HTTP or router `oneshot`. Partition across fragments (disjoint keys): `logview_*.json` fragments own all 27 `/__*` endpoints (partitioned in `logview_groups.json`); `translate_t_core.json` owns `/v1/responses`, `/responses`, `/v1/chat/completions`, `/chat/completions` (4 entries) and `translate_t_search.json` owns `/v1/alpha/search`, `/alpha/search` (2 entries); `proxy_p_part1.json` owns `POST /v1/messages` and `POST /v1/messages/count_tokens` (2 entries). Full 695-ID disjoint assignment lives in `tools/coverage/plan/ownership.json` and is enforced by `merge_maps.py`. Total: 27 + 6 + 2 = 35. |
| Pinned non-code assets | `tools/coverage/assets.sha256.json` | **19** | SHA256 verified by `verify_completeness.py` on every run. |
| Reference golden outputs | `golden/*.jsonl` | **29 files, 45,261 records** | Golden tests in owning crates (`golden_<suite>` test names) comparing Rust outputs to recorded Go outputs. |

Exact `/__` endpoint count: 27 `endpoint::... /__...` entries in `manifest.json` (including both `GET /__config` and `POST /__config` and both `GET /__uilang` and `POST /__uilang`). Total endpoints = 27 + 6 + 2 = 35.

Golden totals verified by counting lines in committed `golden/*.jsonl`:
- `jsonutil`: 3 suites, 14,474 records.
- `config`: 5 suites, 16,305 records.
- `platform`: 1 suite, 65 records.
- `translate`: 10 suites, 9,520 records.
- `recorder`: 5 suites, 2,690 records.
- `proxy`: 5 suites, 2,207 records.
- Sum: 29 suites, **45,261** records.

## Per-package mapping table

`tools/coverage/go_test_inventory.json` (test names only; historical `{file, start_line, end_line}` line maps never existed on `main` — use `git show 5393383:...` for Go bodies) never existed on `main` (it was a temporary port file). Test and subtest names live in `tools/coverage/go_test_inventory.json` and `tools/coverage/manifest.json`; historical Go test bodies at commit `5393383` (tag `v2026.12.22.1`) are read via `git show 5393383:internal/<pkg>/<file>_test.go` (never by walking the cloud working tree); current Rust tests live under `crates/*/tests/`.

| Go package | Top tests | Subtests | Fragment file | Owning Rust crate and test locations | Golden suites covered there |
|---|---:|---:|---|---|---|
| `internal/jsonutil` | 2 | 12 (`TestSetTopLevelJSONValue` in `manifest.json`) | `tools/coverage/maps/jsonutil.json` | `crates/jsonutil` (`src/*` unit tests for private span helpers + `tests/jsonutil_tests.rs` and `tests/golden_jsonutil.rs`) | `jsonutil__locate_top_fields`, `jsonutil__set_top_level`, `jsonutil__helpers` (3 suites, 14,474 records) |
| `internal/config` | 42 | many (in `manifest.json`) | `tools/coverage/maps/config.json` | `crates/config` (`src/*` unit tests + `tests/config_tests.rs` and `tests/golden_config.rs`); also maps ALL 88 `config-key::*` entries to one dedicated named Rust test per key (`config-key::<key>` -> `rust_tests` listing a single exact `--list` test name that loads/exercises that key's serde tag, `ConfigPresence` omitted-vs-present semantics, type/default/effective value), avoiding cross-fragment duplicate ownership | `config__match_model`, `config__materialize_lazy`, `config__parse_load_salvage`, `config__effective`, `config__key_notices` (5 suites, 16,305 records) |
| `internal/platform` | 9 | in `manifest.json` | `tools/coverage/maps/platform.json` | `crates/platform` (`src/*` unit tests + `tests/platform_tests.rs` and `tests/golden_platform.rs`) | `platform__pure` (1 suite, 65 records; skip only the `hijack_os` OS-registry-dependent rows in golden and cover `detect_hijack_risk_with` via mock `SystemProbe`) |
| `internal/docgen` | 1 | in `manifest.json` | `tools/coverage/maps/docgen.json` (written by parent/docgen worker) | `crates/docgen` (`tests/docgen_tests.rs`) + `logview` `doc_test` parity tests | Cross-checked against `docgen::render` vs Go `Render` text |
| `internal/translate` | 137 | in `manifest.json` | `tools/coverage/maps/translate_{t_core,t_tools,t_adaptive,t_streams,t_search}.json` (5 fragments per `plan/translate_groups.json`) | `crates/translate` (`src/**` `#[cfg(test)]` unit tests for private helpers + `tests/*.rs` and `tests/golden_translate.rs`); also maps the 6 `endpoint::POST /v1/responses` `/responses` `/v1/alpha/search` `/alpha/search` `/v1/chat/completions` `/chat/completions` entries | `translate__tool_registry`, `translate__responses_to_anthropic`, `translate__anthropic_to_responses_object`, `translate__off_to_low`, `translate__thinking_stripper`, `translate__dsml`, `translate__search_envelope`, `translate__model_thinking`, `translate__misc_pure`, `translate__stream_traces` (10 suites, 9,520 records) |
| `internal/recorder` | 7 | in `manifest.json` | `tools/coverage/maps/recorder.json` | `crates/recorder` (`src/*` unit tests + `tests/recorder_tests.rs` and `tests/golden_recorder.rs`) | `recorder__sse_stats_sequence`, `recorder__tool_line_parsers`, `recorder__formatters`, `recorder__cache_obs`, `recorder__lineage_pure` (5 suites, 2,690 records) |
| `internal/logview` | 79 | in `manifest.json` | `tools/coverage/maps/logview_{l_scripts,l_api_lang,l_page_grok_doc}.json` (3 fragments per `plan/logview_groups.json`) | `crates/logview` (`src/*` unit tests + `tests/*.rs` with `tests/support/mod.rs` script stubs/shims; real `powershell.exe`, MSYS `sh.exe`, and `node` executions); also maps all 27 `endpoint::* /__*` entries | Covered via `status`/`config`/`page`/`doc`/`script` Go tests and cross-checked by differential console scenarios |
| `internal/proxy` | 295 | in `manifest.json` | `tools/coverage/maps/proxy_p_part{1..6}.json` (6 fragments per `plan/proxy_groups.json`) | Stage A `src/` owner implements production `src/`, `test_internals` re-exports in `src/lib.rs`, `tests/support/mod.rs` (`ProxyRig` + shared helpers), `tests/golden_proxy.rs`, `tests/support_smoke.rs`, and `tests/API_SURFACE.md`. Stage B parallel test workers write `crates/proxy/tests/p_part{1..6}.rs` and fragments `maps/proxy_p_part{1..6}.json` per `plan/proxy_groups.json` (`p_part1` maps `endpoint::POST /v1/messages` and `/count_tokens`) | `proxy__retry_backoff`, `proxy__peek_and_headers`, `proxy__body_analysis`, `proxy__classifier_policies`, `proxy__misc_pure` (5 suites, 2,207 records) |

Note on golden record count: subtotals per crate above (14,474 + 16,305 + 65 + 9,520 + 2,690 + 2,207) sum to exactly **45,261** records across 29 JSONL files.

## Additional coverage beyond the 572 Go tests

1. **Cross-crate black-box binary differential tests** (`tools/differential/diff_harness.py`, HISTORICAL Go parity plan — Go `proxy429-go.exe` `v2026.12.22.1` predates the downstream-invisibility red line, so zero diffs against it are NEVER an acceptance gate for red-line scenarios such as `compactEffort` pin, `noMaxTokenCap` token lift, model/`reasoning` echo, error types or envelope/ID formats; use `diff_harness.py` without `--allow-legacy-diff` for red-line checks or current-binary invariance comparisons): historical text: run release/debug `proxy429` binary vs `proxy429-go.exe` with scripted mock upstreams over real TCP sockets comparing client status/headers/SSE events/JSON bodies and what upstream received. Expand scenarios to cover: multimodal image fallback, search fallback & summary injection & empty-search guard, compactEffort pin, title-refresh tools restoration, degraded config startup and port fallback, hot reload/switch/Responses listener rebind, lazyApply preview endpoint, config rename/delete/new/switch, and loopback hijack note. **Red-line caveat**: comparing against Go `v2026.12.22.1` (`5393383`) requires `--allow-legacy-diff` because Go predates the downstream-invisibility red line; `diff_harness.py` always enforces target red-line checks (`target_redline_violations` must be empty) and validates live `created_at`/`created` timestamps before normalization. Never "fix" current Rust red-line behavior to reduce reference diffs.
2. **Smoke tests**: port `test/smoke/smoke.sh` scenarios (reference copy saved at `assets/smoke/smoke-reference.sh`) to run our built Rust `proxy429.exe -no-tray` against our built `mock429.exe` (and/or Python mock) on non-default ephemeral ports in a non-synced temp dir. Write `test/smoke/smoke.sh` (LF line endings) runnable via MSYS `sh.exe` and run it during Phase E verification.
3. **Concurrency and stress tests**: parallel reload/switch/listener-rebind stress, concurrent streaming + console `__logs/data` polling, concurrent `Flight` append + `SnapshotContent`/`AddFinished` (`cargo test --workspace` default threads plus an explicit stress test).
4. **Hard-rule audit tests**: Rust tests asserting no model names appear in `.ps1`/`.sh` templates or baked script endpoints (except verbatim rule comments and runtime `grok` enumeration in script logic), `.ps1` and `.sh` functional parity, and the verbatim prohibition comments exist in `src/codex.rs`, `src/grok.rs`, `src/claude.rs` (and generating code).

## Skipped-environment accounting

- In the Go baseline on this Windows host, `TestGrokScriptSHXaiApiKeyLifecycle` and `TestClaudeScriptSHLifecycle` (and inner `.sh` subtests where `grokShell` skipped `sh`) skipped because PATH had no MSYS `bash`/`sh` (only WSL `System32\bash.exe`).
- In Rust we locate Git's MSYS `sh.exe` (`C:\Users\aaahzb\AppData\Local\Programs\Git\usr\bin\sh.exe`) and execute the `.sh` tests for real. Therefore those Go tests and subtests map to **passing** Rust tests (`status: "verified"`, `verified_skip` is not used for them). Where a Go `t.Run` subtest only ran partially in Go baseline, `go_subtests` lists only subtests Go actually emitted `run` for; our Rust table-driven tests still execute every table row from the Go test source.
- `verified_skip` is reserved for entries where the same environment dependency is genuinely absent on this machine; all mapped `rust_tests` must still exist in `--list`.

## Cross-platform CI and CD

- GitHub Actions (`.github/workflows/ci.yml`) runs on `ubuntu-latest` (x64), `windows-latest` (x64) and `macos-latest` (arm64): `cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked`, `bash build.sh`, `bash test/smoke/smoke.sh`. Node 22 and Python 3.12 are installed via setup actions for the console JS and TOML assertions. The workflow drops the committed `.cargo/config.toml` mirror so runners fetch from the official crates.io index.
- Release workflow (`.github/workflows/release.yml`) triggers on `v*` tags, builds the same three platforms and publishes `Proxy429-windows-x64.exe` (tray GUI), `Proxy429-linux-x64.tar.gz` and `Proxy429-macOS-AppleSilicon-arm64.tar.gz` (headless).
- Cross-platform test behavior: `.ps1` lifecycle tests require `powershell.exe`; on non-Windows hosts they print a skip notice and return (matching the Go suite, which skips ps1 tests off Windows via `runtime.GOOS`). `.sh` lifecycle tests run against Git-Bash `sh.exe` on Windows and the native POSIX shell (`bash`/`sh`, resolved by `p429_testkit::find_msys_sh`) on Linux/macOS. `testkit::find_msys_sh` returns MSYS `sh.exe` on Windows and `/bin/bash` or `/bin/sh` on Unix.
- `build.sh` defaults: Windows = windowless tray app (`--features tray`, GUI subsystem), Linux/macOS = headless proxy (`--tray` opts into the tray feature). `build.ps1` is the Windows equivalent (`-NoTray` for headless).
