# Parallel test-porting recipe (Wave 2B / 3B / 4B test workers)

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

Historical record (NOT a standing recipe on `main`): this file described how Wave 2B/3B/4B workers ported Go tests into `crates/<crate>/tests/<group>.rs`. All crates and tests are now implemented on `main`. Never follow the frozen-`src/` or `_blocked.rs` instructions below for current work: current maintenance follows `CLAUDE.md` §1 (downstream invisibility), edits `src/` when fixing genuine bugs, updates test expected values when Go tests conflict with the red line, and requires every test target in the workspace to pass.

## Why fan-out is safe here

- Each integration test file `tests/<group>.rs` is its own Cargo test target. Running `cargo test -p <pkg> --locked --offline --test <group>` compiles the crate library and ONLY `tests/<group>.rs` (plus the fixed `tests/support/mod.rs` if you declare `mod support;`). It NEVER compiles sibling workers' unfinished `tests/<other>.rs` files.
- Production code (`src/**`), `Cargo.toml`, `Cargo.lock`, `tests/support/**`, `tests/golden_*.rs`, and other workers' test files are FROZEN for you. Other test workers are running concurrently beside you.

## Hard fences

1. Write ONLY:
   - your assigned `crates/<crate>/tests/<group>.rs` and (optional, for splitting large files cleanly) submodules under `crates/<crate>/tests/<group>/*.rs` declared with `#[path = "<group>/<file>.rs"] mod <name>;` from `<group>.rs` (Cargo compiles every top-level `tests/*.rs` into its own test target, whereas `tests/<group>/*.rs` compiles into your `<group>` target — never create `<group>_blocked.rs` or any other un-ignored failing test target on `main`, since that breaks `cargo test --workspace`), and use distinct test function names so `<name>` in `--list` resolves uniquely (`rn == mapped` or `rn.endswith("::" + mapped)`),
   - your assigned `tools/coverage/maps/<slice>.json` fragment(s),
   - temporary scripts outside the repository in the system temp directory (`$TEMP` / `std::env::temp_dir()`; NEVER create `.tmp*`, `tmp_*`, `.baseline/` or scratch dirs inside `crates/` or the repo root, and delete temp scripts when finished).
2. Historical Wave-B fence (non-binding for current maintenance): Wave-B workers were forbidden from editing `src/**`, `Cargo.toml`, `Cargo.lock`, `tests/support/**`, `tests/golden_*.rs`, other workers' `tests/*.rs` or `tools/coverage/maps/*.json` files, `assets/**`, `golden/**`, `docs/**`, or other crates. On current `main`, red-line fixes MUST edit `src/**` when `src/` is wrong and update `tests/golden_*.rs` assertions and `golden/*.jsonl` `want` values and map `notes` when they pin violating output. (Parallel hygiene still applies: never run `cargo clean` on a shared target dir, never pass `--test-threads=1` to hide parallel race bugs, and use an isolated `CARGO_TARGET_DIR` when needed.) If a test is flaky under parallel execution, fix the test's isolation/synchronization, never serialize the whole suite.
3. Never run git write commands (`git add`, `git commit`, `git checkout`, `git reset`, `git stash`). Parent commits.
4. Historical Go sources are OFF LIMITS to filesystem walks on the cloud path `D:\SynologyDrive\...` (Synology reparse points stall; `.baseline/go-src/` and `tools/golden/src/*.go` no longer exist on `main`). Read historical Go source at commit `5393383` (tag `v2026.12.22.1`) ONLY from git objects via `git show 5393383:internal/<pkg>/<file>.go` or `git grep -n "<pattern>" 5393383 -- internal/<pkg>`. Golden JSONL lives at `golden/*.jsonl` (updated in place for red-line compliance — never regenerate from Go to revert red-line fixes). NEVER point `Glob`, `Grep`, `Get-ChildItem`, `Read`, or Python walks at `D:\SynologyDrive\...` (cloud reparse points stall for minutes).
5. Never call `AskQuestion`. Make reversible choices and record them in your report.
6. PowerShell 5.1: prefix cargo commands with `$env:PATH = [Environment]::GetEnvironmentVariable("Path","Machine") + ";" + [Environment]::GetEnvironmentVariable("Path","User") + ";$HOME\.cargo\bin"`. Write files with the `Write` tool or Python `Path.write_text(..., encoding="utf-8")` (never PowerShell `Out-File -Encoding utf8`, which adds BOM). Write Python scripts to `.py` files via `Write` instead of `python -c` with nested quotes. Set `block_until_ms: 900000` on cargo Shell calls (shared `target/` locks may make you wait on sibling builds).

## How to port Go tests faithfully (Test Behavior, Not Implementation)

1. Read `tools/coverage/go_test_inventory.json` (`packages["internal/<pkg>"].tests`) and `tools/coverage/manifest.json` (`go_subtests`) for assigned historical Go test/subtest names (`go_test_sources.json` `{file, start_line, end_line}` maps never existed on `main`), and read historical Go test bodies from git objects via `git show 5393383:internal/<pkg>/<file>_test.go` (locate file names with `git grep -n "func TestName" 5393383 -- internal/<pkg>`). Always read the current Rust test in `crates/<crate>/tests/` too — its assertions reflect current red-line rules. Also read helper functions in `internal/<pkg>/*_test.go` that your tests call — `tests/support/mod.rs` already ports the shared ones (read `crates/<crate>/tests/support/mod.rs` first!). For small test-local helpers only your file uses, define them locally at the top of your `tests/<group>.rs`.
2. Where a Go test calls a package-internal (unexported in Go) helper:
   - Look in `06-translate.md` / `08-logview.md` / `09-proxy.md` for the public API, and read `crates/<crate>/src/lib.rs` — `src/` owner re-exports internal helpers needed by external tests under `pub mod test_internals` (marked `#[doc(hidden)]`). Call them via `p429_<crate>::test_internals::<fn>` (or directly if already `pub` at crate root).
   - NEVER recreate production logic inside the test to assert against itself. Tests must call the real production crate functions and assert observable outputs (returned values, serialized JSON, HTTP status/headers/body, SSE event sequence, bytes recorded by `MockUpstream`, state snapshots).
3. Never weaken assertions into vague checks, and NEVER let pre-red-line Go expectations override the red line:
   - Keep exact string/byte/JSON equality checks and strict status/content-type/SSE-sequence assertions. Never replace `== expected` with `!actual.is_empty()` or length-only checks.
   - Mandatory red-line carve-out: if a historical Go assertion demands a red-line violation, UPDATE its expected value in place to the strict current red-line behavior and document current semantics in a nearby comment (and map `notes`), keeping the mapped Rust test function name, manifest ID, and `subtest_map` intact.
   - Keep every `t.Run` subtest case and branch covered; `subtest_map` must contain every `go_subtests` entry from `manifest.json`.
   - Pair negative cases with positive controls (e.g. stripping off leaves bytes intact; stripping on removes block and renumbers indices).
4. Parallel-safety:
   - Every test creates fresh `TempDir`/`TempConfigDir`, fresh state instances, and binds `127.0.0.1:0` (ephemeral port) when using real listeners. Never hardcode ports like 8080/8081/9099.
   - Never call `std::env::set_var` / `remove_var` or `std::env::set_current_dir`. Pass explicit env slices (`testkit::child_env_base`, `testkit::script_child_env`) to child processes via `testkit::run_command_timeout`.
   - Use `tokio::time::sleep` or `tokio::time::timeout` (never `std::thread::sleep` inside `#[tokio::test]` multi-thread paths; avoid fixed 50ms sleeps for synchronization where polling with a bounded deadline works).
5. Scripts (`powershell.exe`, MSYS `sh.exe`, `node`) and Python `tomllib`:
   - Follow `docs/porting/PORTING_GUIDE.md` §5 literally: use `testkit::powershell_exe()`, `testkit::find_msys_sh()` (MSYS `sh.exe` is bash 5.3.20 — invoke `<sh> <msys_path(script_path)>` with script path as first positional arg and `testkit::script_child_env` MSYS PATH, never via `bash` on PATH which hits WSL), `testkit::node_exe()`, `testkit::toml_python_argv()`, and `testkit::run_command_timeout` (generous 120s script timeout like Go).
   - On this host `.sh` tests MUST execute for real (do NOT skip them and do NOT use `status: "verified_skip"`).
6. Hard rule from `SOURCE-CLAUDE.md`: setup scripts and console-generated setup endpoints never write model names into coding-tool configs (`Codex`, `Claude Code`, `Grok Build`), except Grok `[model."<id>"]` keys enumerated at install time from the installed Grok binary. Port Go's model-name prohibition tests without weakening them.

## How to handle a failing test (current `main` rule — replaces the retired `_blocked.rs` workflow)

Never leave un-ignored failing `*_blocked.rs` files in `crates/*/tests/`, and never hide failures by deleting tests or adding `#[ignore]`.

1. Classify the failure against `CLAUDE.md` §1 and `docs/DESIGN.md` first (NOT against pre-red-line Go parity):
   - **Genuine Rust bug in `src/`** (violates current spec or downstream-invisibility red line): edit `src/` directly to fix it and keep/strengthen a strict regression test in an existing integration target.
   - **Stale Go assertion or golden `want` that demands a red-line violation**: keep `src/` red-line behavior unchanged and update the test's expected values (or the specific `golden/*.jsonl` `want` fields, serialized in the file's existing canonical JSONL format) to the exact current red-line output. Document the change in a test comment and update `notes` in the corresponding `tools/coverage/maps/<slice>.json` entry.
2. Keep every `manifest.json` entry `status: "verified"` with non-empty `rust_tests` and complete `subtest_map` (never set `status: "pending"` for red-line-driven expectation updates, and never add `*_blocked.rs` entries to map fragments).
3. Never delete a test or weaken an exact equality assertion into `!is_empty()` to hide a failure.

## Verification and manifest fragment

1. Run `cargo test -p <pkg> --locked --offline --test <group>` (fallback without `--offline` only if Cargo says a package must be fetched) until green, then run a SECOND time to prove determinism under default parallel threads.
   - Run `cargo test -p <pkg> --locked --test <group>` (and for current changes run full `cargo test --workspace --locked --no-fail-fast` before finishing) — every test target must compile and pass. Never create `<group>_blocked.rs` targets or leave failing tests unmapped.
   - After mapping, run the CURRENT repository gates: `python -B tools/coverage/verify_completeness.py` and `python -B tools/check_repo_rules.py` (historical `tools/coverage/check_wave.py` no longer exists on `main`). Confirm every manifest entry stays `status: "verified"` with non-empty `rust_tests` and complete `subtest_map`.
2. Get exact test names via `cargo test -p <pkg> --locked --offline --test <group> -- --list` (left of `: test`, e.g. `test_responses_to_anthropic_basic`).
3. Write your fragment `tools/coverage/maps/<slice>.json` as UTF-8 without BOM (`Write` tool or Python `write_text`) containing ONLY your assigned manifest IDs listed in `tools/coverage/plan/ownership.json` for that exact fragment filename (`merge_maps.py` rejects any fragment filename not in `ownership.json` and rejects any ID outside that fragment's `ownership.json` entry):
   - Read `crates/<crate>/tests/API_SURFACE.md` and `crates/<crate>/tests/support/mod.rs` first to learn exact exported function/method names, signatures, and test helpers — do not guess signatures.
   - `{"<manifest_id>": {"rust_tests": ["<exact --list name>", ...], "subtest_map": {"<go_subtests entry>": "<exact --list name or [names]>"}, "status": "verified", "notes": ""}}`
   - Map tests with `"status": "verified"`, non-empty `"rust_tests"`, and every `go_subtests` entry present in `"subtest_map"`. Never write `"status": "pending"` and never leave empty `subtest_map` entries to defer red-line expectation updates; fix the assertion or `src/` and map it green.
   - Confirm programmatically via a Python script (in `.tmp_<group>/`, deleted after):
     - fragment keys are a subset of `manifest.json` IDs and contain zero unknown or other-slice IDs,
     - every `status: "verified"` entry has non-empty `rust_tests` and every `go_subtests` string for that entry in `subtest_map`,
     - every entry has `"status": "verified"` (zero `pending` entries) and zero `*_blocked.rs` test targets exist,
     - every string in `rust_tests` and `subtest_map` appears verbatim in your target's `--list` output.
   - Do NOT run `python tools/coverage/merge_maps.py` or `verify_completeness.py` yourself (they read/write shared files across sibling fragments). Verify your own fragment locally with your Python check and let parent run merge and gate checks after fan-out finishes.

## Final report format

Open with the goal sentence and verdict `PASS`, `ISSUES`, or `BLOCKED`.
Include: exact `cargo test` command(s) run and pass counts (all green, zero `_blocked.rs` targets); number of assigned manifest `go_test` IDs mapped (`status: "verified"`); total `go_subtests` mapped; fragment path; red-line expected-value updates made with rationale; confirmation `.tmp_<group>` deleted. Never claim `PASS` while any test fails.
