# Proxy429 Go-to-Rust port: worker recipe, verification contract, and fences

Every implementation worker reads this file and `ARCHITECTURE.md` before writing code. The bar in your kickoff brief is the whole bar; these are standing project fences that apply to every slice.

## 1. Hard fences (never cross)

1. Source Go repo is read-only: `D:\SynologyDrive\LIFE\InProgress\260919老婆机会\proxy429开源`.
   - Never write, create, rename, or delete any file inside it.
   - Never run `Get-ChildItem -Recurse` or recursive `ls` on it (Synology Drive reparse points stall for minutes). Also NEVER point `Glob` or `Grep` tools at `D:\SynologyDrive...` — ripgrep walks the cloud working tree and hydrates placeholders. Search Go source ONLY with `git -C "<repo>" grep -n "<pattern>" HEAD -- internal/<pkg>` (reads git object DB, never touches cloud working tree) and list files with `git -C "<repo>" ls-files internal/<pkg>`. Read individual `.go` files with the `Read` tool at exact paths (`Read` on a file path does no directory walk) at line ranges from `tools/coverage/go_test_sources.json` or your brief.
2. Write only inside your assigned directories (named in your brief, typically `crates/<crate>/src/`, `crates/<crate>/tests/`, and your own `tools/coverage/maps/<slice>.json`).
   - Never edit root `Cargo.toml`, `Cargo.lock`, other crates' directories, `assets/**`, `ARCHITECTURE.md`, or `tools/coverage/manifest.json`.
   - External dependencies are pre-declared in your crate's `Cargo.toml` by the parent. Do not edit `Cargo.toml` or `Cargo.lock`; use the declared dependencies. If a dependency is genuinely missing, report it in your final response (`BLOCKED` or `ISSUES` with the exact crate+version needed) or work around it with stdlib/already-declared crates — never edit `Cargo.toml`.
3. Git safety: do not run `git add`, `git commit`, `git checkout`, `git reset`, or any git write command. The parent reviews and commits per verifiable unit.
4. No user prompts: never call `AskQuestion` or ask the human to do work for you. Make reversible choices yourself and record what you chose in your report. Read `C:\Users\aaahzb\.grok\installed-plugins\c--users-aaahzb--grok-marketplace-cache-81640345a3b4ae3-0fb9796b\skills\poteto-mode\worker.md` first in every session.
5. Hard rule from `SOURCE-CLAUDE.md`: NEVER write any model name explicitly into coding-tool configuration (`Codex`, `Claude Code`, `Grok Build`, ...).
   - Setup scripts (`.ps1` and `.sh` templates under `assets/scripts/` and everything served by `/__*setup*` endpoints or written by `docgen`/console code) configure connectivity only: provider id, `base_url`, `wire_api`, auth placeholder, context-window / auto-compact keys, and capability flags (`supports_standalone_web_search = true`, `web_search = "live"`).
   - No model pin, default model, model catalog (`model_catalog_json`, `proxy429-models.json`), renamed slug, or hardcoded model list in config files, env vars, or generated setup artifacts.
   - Keep the prohibition comment verbatim in every setup script and in the console code that generates or serves them (it is already verbatim in `assets/scripts/*`; preserve those strings in Rust template-baking code).
   - Sole exception: Grok Build `[model."<id>"]` context-window tables whose `<id>` keys are read from the installed Grok binary at install time; no model name literal may live in the script.
   - `.ps1` and `.sh` setup scripts must remain functionally identical.
6. Do not modify `assets/**`: those files are byte-pinned against SHA256 (`tools/coverage/assets.sha256.json`) and verified by `verify_completeness.py`. Reference them with `include_str!` / `include_bytes!` (or `assets_path(...)` helper) rather than copying their contents into Rust source strings.

## 2. Recipe: porting Go behavior faithfully

1. Read the full relevant Go source file(s) before writing logic, not only function signatures. Port branches in the same precedence order as Go; early-return conditions and fallback order are behavior. Keep Go's package/module grouping in your crate modules so each Go file maps to an obvious Rust module (`handler.go` -> `src/handler.rs`, `responses_tools.go` -> `src/responses_tools.rs`, etc.). One Go source file per Rust module minimizes reader load and makes cross-checking straightforward.
2. Match Go's text surgery vs re-marshal choice:
   - Where Go edits raw bytes via `jsonutil.LocateTopFields` / `SetTopLevelJSONValue` / span splicing (preserving field order, indentation, CRLF/LF, and untouched fields byte-for-byte), Rust MUST use byte-slice spans and return byte-preserved `Vec<u8>` / `String`. Never re-serialize the whole JSON object where Go spliced bytes.
   - Where Go unmarshals to `map[string]interface{}` and re-marshals with `json.Marshal` (sorted keys, HTML-escaped `<`, `>`, `&` to `\u003c` etc. — remember Rust `serde_json` does NOT escape HTML characters by default, so if a test or hash depends on Go's exact `json.Marshal` string encoding, check Go's exact function and golden vectors; structural JSON comparisons use `serde_json::Value`), match that path.
3. JSON values and numbers:
   - `jsonutil` provides Go-equivalent helpers for `serde_json::Value` (`to_int64`, `as_obj`, `as_arr`, `as_str`, `obj_str`, `locate_top_fields`, `set_top_level_json_value`) — use them instead of ad-hoc casts. `ToInt64` in Go accepts `float64`/`int`/`int64`/`json.Number` integer text and returns `0` for strings/bools/nil (verified by `golden/jsonutil__helpers.jsonl`).
   - Note `serde_json::Value` equality between `1` and `1.0` is `false` in Rust while Go's `float64` `==` is `true`. When comparing JSON semantically in tests where a number could be `100` vs `100.0`, compare via canonical value or check Go's actual marshaled output (Go `json.Marshal` prints `float64(100)` as `100`). All golden vectors come from `json.Marshal` output, so they already have `100` formatting.
4. Config presence: `ConfigPresence` tracks which JSON keys were literally present (case-insensitive `Written(key, nonzero)`, matching Go's case-insensitive struct field matching). Never conflate "omitted" with `false`/`""` when `Presence` metadata exists. Programmatic struct construction (`Presence` empty/none) uses the `nonzero` fallback like Go's `ConfigPresence.Written` (`nil` map = fallback to `nonzero`; non-nil empty map = real JSON object with no recognized keys — preserve that distinction with `Option<HashSet<String>>` where `None` = no metadata and `Some(set)` = captured presence!).
5. Context metadata never leaks to upstream headers: pass Go's `context` values (`CtxKeyTranslated`, `CtxKeyConvID`, `CtxKeyThink`, `CtxKeyNone2Low`, `CtxKeyReqDown`, search replay, alpha search) via the typed `RequestMeta` / `RequestContext` struct in `Request`, never as HTTP headers.
6. Time, randomness, concurrency:
   - `tokio` async I/O throughout network paths; do not block a tokio worker thread with `std::thread::sleep` (use `tokio::time::sleep` and `tokio::select!` for cancellation).
   - Random jitter in backoff uses `rand::random::<f64>()` (`[0, 1)` uniform), matching Go `rand.Float64()`.
   - `Flight` and shared stores use the interior mutability defined in `ARCHITECTURE.md`. Keep critical sections short, never hold a lock across `.await`, and follow the lock ordering in `ARCHITECTURE.md` (never lock `Finished` while holding a single flight's inner mutex unless `ARCHITECTURE.md` explicitly orders it that way).
   - Log via `log` crate (`log::info!` / `log::warn!` / `log::error!`) or the logger helper in `recorder` so logs reach the log ring and web console like Go's `log.Printf`.


7. UTF-8 byte-slice safety: Go `s[:n]` and `copy(dst, src)` are BYTE operations and can split a UTF-8 multi-byte character. In Rust NEVER slice `&s[..n]` or `&s[i..]` on a `String`/`&str` unless the boundary is a known ASCII delimiter position (`is_char_boundary` verified); slice `s.as_bytes()[..n]` into a `Vec<u8>` (or `String::from_utf8_lossy` when returning `String`) so multibyte inputs never panic. Where Go re-marshals a string containing invalid UTF-8 bytes, Go `encoding/json` replaces invalid sequences with `\ufffd` — `String::from_utf8_lossy` produces `\u{fffd}` identically.

## 3. Verification contract: tests must prove behavior and run green

1. Port every assigned Go test from `tools/coverage/go_test_sources.json` (`file`, `start_line`, `end_line`), including every `t.Run` subtest case table (each subtest case becomes a test row / loop assertion or an individually named `#[test]` mapped in `subtest_map`).
2. Test behavior, not implementation:
   - Assert observable outcomes: returned values, serialized JSON fields, HTTP status/headers/body, SSE event sequence, bytes received by the mock upstream, state read back through public snapshot/query methods.
   - Pair "never happens" with a positive case where it does happen (e.g., not stripped when `convertOff2Low` is off AND stripped when on).
   - Do not weaken assertions from the Go test (e.g., do not replace an equality check with `assert!(len > 0)`). When Go compares exact strings or structs, compare exact values in Rust.
3. Parallel-safety (mandatory, `cargo test` runs threads in parallel):
   - Every test uses its own isolated state instances and its own `tempfile::TempDir()` for config files, `program-settings.txt`, `active-config.txt`, and heatmap files.
   - Bind TCP listeners on `127.0.0.1:0` (OS-assigned free port) and read back `.local_addr()`. Never bind fixed ports (8080, 8081, 9090...).
   - Never call `std::env::set_var` / `remove_var` in tests (process-global race). If a function reads env or OS state, factor it to take an explicit lookup parameter or test the pure helper.
   - Never write to the real user config directory or current workspace directory.
4. Golden oracle tests:
   - `golden/*.jsonl` files (at workspace root `golden/`) hold 45,261 reference records generated from the real Go code, verified bit-for-bit deterministic across 3 runs.
   - Format: one JSON object per line. Inspect each suite's fields (`in_b64` base64-encoded raw input bytes, `want` expected output, etc.).
   - Write Rust golden tests using the shared test helper (`testkit` crate once scaffolded, or `crates/<crate>/tests/golden_common/mod.rs` if `testkit` is not a dependency of your crate — check your brief) reading the JSONL file via `env!("CARGO_MANIFEST_DIR")` + `../../golden/<file>.jsonl`. Decode `in_b64` with base64 (standard alphabet with padding), run the Rust function, and compare `want` fields (byte-exact for `*_b64`, JSON-exact for objects, and `min_ns <= actual_ns <= max_ns` for `proxy__retry_backoff` rows where `is_ra == false`).
   - `proxy__retry_backoff`: when `is_ra` is true, `ns` is exact (`actual_ns == want.ns`); when false, assert `want.min_ns <= actual_ns && actual_ns <= want.max_ns`.
   - Name golden tests `golden_<suite_stem>` (e.g. `golden_jsonutil_set_top_level`) and list them in your manifest fragment notes or as additional `rust_tests` entries.
5. Script and translation assets (verified on this exact host — follow these rules literally):
   - `powershell.exe` is found by `testkit::powershell_exe()` (`C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe`), `node` by `testkit::node_exe()`, and Python `tomllib` argv by `testkit::toml_python_argv()` (for `assertValidTOML` ports).
   - MSYS shell: this host has a minimal Git/MinGit install (`%LOCALAPPDATA%\Programs\Git\usr\bin\sh.exe`) with NO `bash.exe` anywhere. `sh.exe` IS GNU bash 5.3.20 in POSIX mode (`BASH_VERSION` is set, arrays supported). `testkit::find_msys_sh()` and `testkit::find_msys_bash()` both return this verified MSYS `sh.exe` (rejecting `System32` WSL launchers via `[ -d /c/Windows ]`).
   - Invoke `.sh` scripts EXACTLY like Go (`exec.CommandContext(ctx, shell, msysPath(scriptPath))`): pass the MSYS script path (`testkit::msys_path(&script_path)`) as the FIRST positional argument to `sh.exe` (NOT `-c`, and do NOT execute `script.sh` via kernel shebang). This runs the script in-process in `sh.exe` and bypasses `#!/usr/bin/env bash` (which would otherwise resolve `bash` to `/c/Windows/system32/bash` WSL!). `find_msys_bash()` returning `sh.exe` is intentional and matches Go's documented `sh` fallback in `grokShell` (`grok_script_test.go:482`).
   - Child `PATH` for `.sh` runs MUST be MSYS-form (`stub1:stub2:/usr/local/bin:/usr/bin:/bin`), never Windows `C:\...` paths. Use `testkit::script_child_env(Some(&home), &[&stub_dir], &[("SHELL", "/bin/bash"), ...])` which builds exact MSYS `PATH`, MSYS `HOME`, and keeps `SystemRoot`/`TEMP`/`TMP` from `child_env_base` (needed by `/tmp` fstab mapping and `mktemp`).
   - Missing coreutils in this MinGit `usr/bin`: `sleep.exe`, `chmod.exe`, `cygpath.exe` are NOT present. The setup `.sh` scripts themselves never call `sleep`/`chmod`/`cygpath` (only `readlink`, `grep`, `sed`, `awk`, `cat`, `mv`, `cp`, `rm`, `mkdir`, `mktemp`, `uname`, `printf`, etc., all present). In your OWN inline shell snippets never call `sleep` or `chmod`; for a timed delay in bash use the builtin `read -t 0.3 < /dev/zero || true` (verified 0.31s). Do not put `chmod +x` in script execution steps — pass the script path directly to `sh.exe` instead.
   - Run child processes with `testkit::run_command_timeout(program, args, env, cwd, stdin_bytes, Duration::from_secs(120)).await` — it writes stdin and drains stdout+stderr concurrently (no 64KB pipe deadlock), kills on timeout, and never touches parent `std::env`. `.sh` lifecycle tests that Go skipped (`TestClaudeScriptSHLifecycle`, `TestGrokScriptSHXaiApiKeyLifecycle`) MUST run here and be marked `verified` (never `verified_skip`).
   - JS tests run under `node` (`node --check` syntax check per `lang_test.go`, executing extracted functions via `testkit::extract_js_func` per `parse_test.go`).
6. Before reporting done, run from `D:\SVN_Cursor\Proxy429-Rust` with `C:\Users\aaahzb\.cargo\bin` on `PATH`:
   - `cargo test -p <your_crate> --offline` (or online if lock needs refresh — Cargo.lock is pre-generated) and make every test pass. Do not use `-- --test-threads=1` to hide parallel race bugs; default parallel execution must pass.
   - Run it a second time to confirm stability (no flaky timing tests; use explicit synchronization channels or generous-but-bounded polling deadlines rather than fixed 50ms sleeps where possible).
   - For each mapped Rust test name you record in your manifest fragment, confirm it appears in `cargo test -p <your_crate> -- --list` output.
7. Manifest fragment (`tools/coverage/maps/<slice>.json`):
   - Write fragment JSON using the `Write` tool or Python `Path.write_text(..., encoding="utf-8")`. Never use PowerShell 5.1 `Out-File -Encoding utf8` to write source/test files or JSON (it prepends a UTF-8 BOM, which also corrupts `.sh` scripts — `merge_maps.py` tolerates BOM in JSON fragments, but `.sh` scripts and Rust source must stay BOM-free).
   - JSON object: `{ "<manifest_entry_id>": {"rust_tests": ["<name from --list>"], "subtest_map": {"<go subtest full name>": "<name from --list>"}, "status": "verified", "notes": ""} }`.
   - Manifest entry IDs look like `internal/config::TestLoadConfigVars`, `config-key::listen`, `endpoint::GET /__logs`. Only include IDs assigned to your slice (no duplicate keys across fragments).
   - Every `subtest` listed in `manifest.json` under `go_subtests` for that test must appear in `subtest_map` (pointing to the Rust test that covers that subtest's cases, or a list of Rust tests).
8. Final report format: verdict `PASS`, `ISSUES`, or `BLOCKED`; goal line; crate/slice summary; exact `cargo test` pass count and command run; any Go behavior that was ambiguous and how you resolved it (with file:line evidence); any known gaps. Never claim `PASS` if tests failed or were skipped beyond the documented environment guards.

## 8. Multi-owner crate workflow (`src/` owner readiness for parallel test fan-out)

Large crates (`translate` 137 tests, `logview` 79, `proxy` 295) use two stages so `src/` logic gets one coherent owner and test porting parallelizes without compile collisions. (`recorder` with 7 tests + 5 golden suites and `jsonutil`/`config`/`platform` each use one owner for `src/` and tests.)

`src/` owner must deliver, all green together:
1. Complete production modules in `crates/<crate>/src/` with exact contract signatures (`06-translate.md` / `07-recorder.md` / `08-logview.md` / `09-proxy.md`) and zero `unimplemented!()` / `todo!()`.
2. A `#[doc(hidden)] pub mod test_internals` block in `crates/<crate>/src/lib.rs` re-exporting every crate-internal helper (`pub(crate)` functions, types, constants, and struct fields or snapshot constructors for fields) that Go package-internal tests call directly and that integration tests in `tests/*.rs` cannot reach through the top-level `pub` API. Example:
   ```rust
   #[doc(hidden)]
   pub mod test_internals {
       pub use crate::responses_tools::{canonical_json_for_test as canonical_json, ...};
   }
   ```
   Keep the contract-specified `pub` items at crate root (or the exact module paths given in the contract) AND re-export in `test_internals` if helpful. Document `test_internals` items in `lib.rs` comments so external test workers know exact names/signatures without reading all of `src/`.
3. `crates/<crate>/tests/support/mod.rs` (`mod support;` in each `tests/*.rs` file): ports shared Go test harness helpers (`testhelpers_test.go` equivalents, SSE chunk collectors, recorder/test `NextHandler` builders, and for `proxy` the `ProxyRig` per `docs/contracts/10-mock429-testkit.md` line 40 with isolated `TempConfigDir`, real ephemeral `127.0.0.1:0` servers or in-process `NextHandler` calls, and clean `Drop` teardown cancelling tasks/listeners). It must compile cleanly and expose `pub` items so downstream test workers never edit `tests/support/`.
4. Golden suites in `crates/<crate>/tests/golden_<crate>.rs` named `golden_<suite_stem>` (using `testkit::read_golden_jsonl` + `testkit::b64_decode` or `base64` directly) — all passing. Plus a smoke test `crates/<crate>/tests/support_smoke.rs` with `mod support;` proving `tests/support/mod.rs` helpers work.
5. `src/` unit tests (`#[cfg(test)] mod tests`) for tightly private helpers where appropriate.
6. Leave a short `## Public and test_internals API surface` reference file at `crates/<crate>/tests/API_SURFACE.md` (plain Markdown list of exact function/method signatures and struct field names from `lib.rs` and `test_internals`, plus what is in `tests/support/mod.rs` with signatures) so parallel test workers in Wave 2B/3B/4B can write tests against exact names on the first try instead of guessing. `tests/API_SURFACE.md` is documentation-only inside `tests/`; test workers read it and do not edit it.

