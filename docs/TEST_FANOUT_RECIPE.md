# Parallel test-porting recipe (Wave 2B / 3B / 4B test workers)

This file is the standing recipe for workers that port Go tests into `crates/<crate>/tests/<group>.rs` AFTER a single `src/` owner has implemented and frozen the crate's production code and shared test support module.

## Why fan-out is safe here

- Each integration test file `tests/<group>.rs` is its own Cargo test target. Running `cargo test -p <pkg> --locked --offline --test <group>` compiles the crate library and ONLY `tests/<group>.rs` (plus the fixed `tests/support/mod.rs` if you declare `mod support;`). It NEVER compiles sibling workers' unfinished `tests/<other>.rs` files.
- Production code (`src/**`), `Cargo.toml`, `Cargo.lock`, `tests/support/**`, `tests/golden_*.rs`, and other workers' test files are FROZEN for you. Other test workers are running concurrently beside you.

## Hard fences

1. Write ONLY:
   - your assigned `crates/<crate>/tests/<group>.rs` and (optional, for splitting large files cleanly) submodules under `crates/<crate>/tests/<group>/*.rs` declared with `#[path = "<group>/<file>.rs"] mod <name>;` from `<group>.rs` (NEVER create another top-level `tests/*.rs` file except the optional `<group>_blocked.rs` below — Cargo compiles every top-level `tests/*.rs` into its own test target, whereas `tests/<group>/*.rs` compiles into your `<group>` target), and use distinct test function names so `<name>` in `--list` resolves uniquely (`rn == mapped` or `rn.endswith("::" + mapped)`),
   - (optional, ONLY for proven `src/` bugs) `crates/<crate>/tests/<group>_blocked.rs`,
   - your assigned `tools/coverage/maps/<slice>.json` fragment(s),
   - temporary scripts under `.baseline/tmp-<group>/` (gitignored workspace dir; NEVER create `.tmp*` or `tmp_*` inside `crates/`, and delete `.baseline/tmp-<group>/` before finishing).
2. Never edit `src/**`, `Cargo.toml`, `Cargo.lock`, `tests/support/**`, `tests/golden_*.rs`, other workers' `tests/*.rs` or `tools/coverage/maps/*.json` files, `assets/**`, `golden/**`, `docs/**`, or other crates. Never run `cargo clean`, never set `CARGO_TARGET_DIR`, never pass `--test-threads=1`. If a test is flaky under parallel execution, fix the test's isolation/synchronization, never serialize the whole suite.
3. Never run git write commands (`git add`, `git commit`, `git checkout`, `git reset`, `git stash`). Parent commits.
4. Source Go repo `D:\SynologyDrive\LIFE\InProgress\260919老婆机会\proxy429开源` is strictly read-only and OFF LIMITS to filesystem tools. A complete read-only snapshot of tracked `internal/` (and `go.mod`, `docs/`, `build.sh`) at HEAD is already extracted at `D:\SVN_Cursor\Proxy429-Rust\.baseline\go-src\` — read ALL Go files from `.baseline\go-src\internal\...` with `Read`/`Grep`/`Glob`. Golden generator sources are already at `tools/golden/src/*.go` and golden JSONL at `golden/*.jsonl`. NEVER point `Glob`, `Grep`, `Get-ChildItem`, `Read`, or Python walks at `D:\SynologyDrive\...` (cloud reparse points stall for minutes).
5. Never call `AskQuestion`. Make reversible choices and record them in your report.
6. PowerShell 5.1: prefix cargo commands with `$env:PATH = [Environment]::GetEnvironmentVariable("Path","Machine") + ";" + [Environment]::GetEnvironmentVariable("Path","User") + ";$HOME\.cargo\bin"`. Write files with the `Write` tool or Python `Path.write_text(..., encoding="utf-8")` (never PowerShell `Out-File -Encoding utf8`, which adds BOM). Write Python scripts to `.py` files via `Write` instead of `python -c` with nested quotes. Set `block_until_ms: 900000` on cargo Shell calls (shared `target/` locks may make you wait on sibling builds).

## How to port Go tests faithfully (Test Behavior, Not Implementation)

1. Read `tools/coverage/go_test_sources.json["<go_package>"]` for your assigned Go test names to get exact `{file, start_line, end_line}` and read EVERY assigned Go test function's full body from its exact Go file via `Read`. Also read helper functions in `internal/<pkg>/*_test.go` that your tests call — `tests/support/mod.rs` already ports the shared ones (read `crates/<crate>/tests/support/mod.rs` first!). For small test-local helpers only your file uses, define them locally at the top of your `tests/<group>.rs`.
2. Where a Go test calls a package-internal (unexported in Go) helper:
   - Look in `06-translate.md` / `08-logview.md` / `09-proxy.md` for the public API, and read `crates/<crate>/src/lib.rs` — `src/` owner re-exports internal helpers needed by external tests under `pub mod test_internals` (marked `#[doc(hidden)]`). Call them via `p429_<crate>::test_internals::<fn>` (or directly if already `pub` at crate root).
   - NEVER recreate production logic inside the test to assert against itself. Tests must call the real production crate functions and assert observable outputs (returned values, serialized JSON, HTTP status/headers/body, SSE event sequence, bytes recorded by `MockUpstream`, state snapshots).
3. Never weaken assertions from Go:
   - Keep exact string/byte/JSON equality checks. Never replace `== expected` with `!actual.is_empty()`.
   - Port every `t.Run` subtest case (including table rows not emitted in baseline) and every branch of the test. `subtest_map` in your fragment must contain every `go_subtests` entry from `manifest.json` for each assigned test ID.
   - Pair negative cases with positive controls (e.g. stripping off leaves bytes intact; stripping on removes block and renumbers indices).
4. Parallel-safety:
   - Every test creates fresh `TempDir`/`TempConfigDir`, fresh state instances, and binds `127.0.0.1:0` (ephemeral port) when using real listeners. Never hardcode ports like 8080/8081/9099.
   - Never call `std::env::set_var` / `remove_var` or `std::env::set_current_dir`. Pass explicit env slices (`testkit::child_env_base`, `testkit::script_child_env`) to child processes via `testkit::run_command_timeout`.
   - Use `tokio::time::sleep` or `tokio::time::timeout` (never `std::thread::sleep` inside `#[tokio::test]` multi-thread paths; avoid fixed 50ms sleeps for synchronization where polling with a bounded deadline works).
5. Scripts (`powershell.exe`, MSYS `sh.exe`, `node`) and Python `tomllib`:
   - Follow `docs/PORTING_GUIDE.md` §5 literally: use `testkit::powershell_exe()`, `testkit::find_msys_sh()` (MSYS `sh.exe` is bash 5.3.20 — invoke `<sh> <msys_path(script_path)>` with script path as first positional arg and `testkit::script_child_env` MSYS PATH, never via `bash` on PATH which hits WSL), `testkit::node_exe()`, `testkit::toml_python_argv()`, and `testkit::run_command_timeout` (generous 120s script timeout like Go).
   - On this host `.sh` tests MUST execute for real (do NOT skip them and do NOT use `status: "verified_skip"`).
6. Hard rule from `SOURCE-CLAUDE.md`: setup scripts and console-generated setup endpoints never write model names into coding-tool configs (`Codex`, `Claude Code`, `Grok Build`), except Grok `[model."<id>"]` keys enumerated at install time from the installed Grok binary. Port Go's model-name prohibition tests without weakening them.

## When `src/` has a real bug that makes a faithful Go test fail

Do NOT edit `src/` (frozen, shared) and do NOT weaken the assertion.

1. First prove from Go source (`file:line`) or golden vectors that Go's expected behavior is what the test asserts and your call sequence matches Go's test setup.
2. Put the faithful test in `crates/<crate>/tests/<group>_blocked.rs` (a separate integration target you own) and keep it UN-ignored there (so `cargo test -p <pkg> --test <group>_blocked` demonstrates the failure against `src/`).
3. Keep your main `tests/<group>.rs` 100% passing with all other assigned tests (map those green tests in your fragment).
4. In your final report add `## Src Bugs Found` with each blocked test name (and its `<group>_blocked.rs` file), failing Rust assertion output, exact expected Go behavior with `Go file:line` evidence, and suspected `src/` function at fault. Parent will fix `src/`, run `<group>_blocked` to green, and complete its manifest mapping. Never hide a real failure by deleting the test.

## Verification and manifest fragment

1. Run `cargo test -p <pkg> --locked --offline --test <group>` (fallback without `--offline` only if Cargo says a package must be fetched) until green, then run a SECOND time to prove determinism under default parallel threads.
   - NEVER run bare `cargo test -p <pkg>` (without `--test <group>`) during parallel test fan-out: sibling half-written `tests/<other>.rs` targets would fail to compile. If you also created `<group>_blocked.rs` documenting proven `src/` bugs, run `cargo test -p <pkg> --locked --offline --test <group>_blocked` and record its failure output for `## Src Bugs Found` (leave main `<group>` green).
   - Do NOT run `python tools/coverage/check_wave.py` yourself — the parent runs `check_wave.py` centrally after the wave finishes (its git-scope check flags sibling workers' in-progress files unless the parent passes sibling allowances, so parent-owned verification is authoritative).
2. Get exact test names via `cargo test -p <pkg> --locked --offline --test <group> -- --list` (left of `: test`, e.g. `test_responses_to_anthropic_basic`).
3. Write your fragment `tools/coverage/maps/<slice>.json` as UTF-8 without BOM (`Write` tool or Python `write_text`) containing ONLY your assigned manifest IDs listed in `tools/coverage/plan/ownership.json` for that exact fragment filename (`merge_maps.py` rejects any fragment filename not in `ownership.json` and rejects any ID outside that fragment's `ownership.json` entry):
   - Read `crates/<crate>/tests/API_SURFACE.md` and `crates/<crate>/tests/support/mod.rs` first to learn exact exported function/method names, signatures, and test helpers — do not guess signatures.
   - `{"<manifest_id>": {"rust_tests": ["<exact --list name>", ...], "subtest_map": {"<go_subtests entry>": "<exact --list name or [names]>"}, "status": "verified", "notes": ""}}`
   - Map tests currently passing green in `<group>.rs`. Entries with zero blocked assertions get `status: "verified"` and non-empty `rust_tests` plus every `go_subtests` key in `subtest_map`. If an entry has ANY test or `go_subtest` blocked by a proven `src/` bug, write its fragment entry as `{"rust_tests": [], "subtest_map": {}, "status": "pending", "notes": "see Src Bugs Found in group report"}` (never half-verify an entry with missing subtests).
   - Confirm programmatically via a Python script (in `.tmp_<group>/`, deleted after):
     - fragment keys are a subset of `manifest.json` IDs and contain zero unknown or other-slice IDs,
     - every `status: "verified"` entry has non-empty `rust_tests` and every `go_subtests` string for that entry in `subtest_map`,
     - every `status: "pending"` entry is listed in `## Src Bugs Found`,
     - every string in `rust_tests` and `subtest_map` appears verbatim in your target's `--list` output.
   - Do NOT run `python tools/coverage/merge_maps.py` or `verify_completeness.py` yourself (they read/write shared files across sibling fragments). Verify your own fragment locally with your Python check and let parent run merge and gate checks after fan-out finishes.

## Final report format

Open with the goal sentence and verdict `PASS`, `ISSUES`, or `BLOCKED`.
Include: exact `cargo test` command(s) run and pass counts from BOTH runs; number of assigned manifest `go_test` IDs mapped (and any deferred to `<group>_blocked.rs`); total `go_subtests` mapped; fragment path; `## Src Bugs Found` (or `None`); ambiguities resolved with Go `file:line` evidence; confirmation `.tmp_<group>` deleted. There is NO byte or line cap on tests or your report.
