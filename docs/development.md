# Proxy429 contributor guide

This guide is for contributors who build, test, or modify Proxy429. The Reference section records facts about the workspace, build outputs, and CI workflows. The How-to guides section gives steps for common contributor tasks.

For user configuration and behavior switches, read the [Usage Guide](usage.md). For protocol, routing, and caching internals, read [Design and Architecture](DESIGN.md). The repository hard rules live in [CLAUDE.md](../CLAUDE.md).

## Reference

### Workspace overview

Proxy429 on `main` is a pure Rust Cargo workspace (`Cargo.toml` has `[workspace]` and `resolver = "2"`, and `workspace.package` sets `edition = "2021"`). Building, testing, and running Proxy429 on `main` requires no Go toolchain.

The last Go implementation is at commit `5393383` (tag `v2026.12.22.1` on `origin`, and the local branch `go-final` when present). Tags created before the Rust merge remain in Git history. Never add Go sources (`*.go`, `go.mod`, or `go.sum`) back to `main`.

The workspace builds three binaries:

| Binary | Package | Source path | Role |
|---|---|---|---|
| `proxy429` | `p429-proxy` | `crates/proxy/src/main.rs` (library in `crates/proxy/src/lib.rs`) | Local proxy server with retries, routing, protocol translation, recording, web console at `/__logs`, and optional system tray or menu bar GUI behind the `tray` Cargo feature |
| `mock429` | `p429-mock429` | `crates/mock429/src/main.rs` (`autolib = false`) | Scripted mock upstream for smoke tests. Listens on `127.0.0.1:9099` by default and honors the `MOCK429_LISTEN` environment variable |
| `docgen` | `p429-docgen` | `crates/docgen/src/bin/docgen.rs` (library in `crates/docgen/src/lib.rs`) | Renders `assets/console-doc/doc-zh.html` and `doc-en.html` into `crates/logview/src/doc_generated.rs`, or checks sync with `-check` (or `--check`) |

Run a built proxy directly with flags such as `-config <path>`, `-no-tray`, and `-version` (or `--version`). Use `-h` for help. Single-dash and double-dash forms work for these flags. `test/smoke/smoke.sh` launches `release/proxy429` with `-config <scratch>/config.json` and `-no-tray` after `build.sh` has produced the binaries. The default Anthropic-compatible listener is `127.0.0.1:8080` with the console at `http://127.0.0.1:8080/__logs`. The optional `responses_listen` listener serves Responses and Chat Completions traffic (the config template sets `127.0.0.1:8081`).

### Workspace layout

The workspace has 11 member crates:

| Package | Path | Responsibility |
|---|---|---|
| `p429-jsonutil` | `crates/jsonutil` | Go-compatible JSON scanning, top-level field lookup and rewriting, string quoting, and compact or line JSON encoding |
| `p429-config` | `crates/config` | Config types, Go-compatible JSON decoding and error text, `vars` variable expansion, pattern-array expansion, legacy key rename, enum validation, `lazyApply`, route and model matching, broken-config salvage, and per-instance `ConfigState` |
| `p429-platform` | `crates/platform` | OS and UI language detection, read-only system-proxy loopback watchdog (`proxycheck`), network guard, and startup failure dialogs, using per-instance `PlatformState` |
| `p429-pipeline` | `crates/pipeline` | Shared request and response types, `ResponseControl`, `FlightTap` byte sinks, translated-kind labels, and search replay context and masks |
| `p429-docgen` | `crates/docgen` | Console document loader and Rust raw-string renderer plus the `docgen` binary |
| `p429-testkit` | `crates/testkit` | Shared test utilities for temp directories, mock upstreams, MSYS and PowerShell shells, Node.js, and Python `tomllib` checks |
| `p429-mock429` | `crates/mock429` | Mock upstream binary (`mock429`) that serves deterministic Anthropic SSE, JSON, error, search, and slow-stream responses |
| `p429-translate` | `crates/translate` | Anthropic Messages and OpenAI Responses plus Chat Completions translation, streaming conversion, thinking and tool mapping, `off` to `low` upgrade (`off2low`), DSML parsing, search envelopes, and translated request serving |
| `p429-recorder` | `crates/recorder` | Flight recording, statistics, cache observation, SSE and tool-call stats parsing, log ring buffer, 48-hour heatmap, and message-lineage tracking and archive |
| `p429-logview` | `crates/logview` | Localhost-only web console, status and config APIs, English and Chinese page rendering, docs viewer data, and setup-script baking and serving |
| `p429-proxy` | `crates/proxy` | Proxy entry point and runtime wiring for HTTP listeners, request handling, forwarding, retries, search guard, config reload, and tray GUI (`tray` feature) |

Internal dependency layering:

- Base crates with no internal `p429-*` dependencies are `jsonutil`, `config`, `platform`, `pipeline`, `docgen`, and `mock429`.
- `testkit` depends only on `pipeline` inside the workspace. Every crate that uses `testkit` declares it in `[dev-dependencies]`, so dev-dependencies never form Cargo cycles.
- `translate` depends on `pipeline`, `config`, `jsonutil`, and `platform`.
- `recorder` depends on `pipeline` and `jsonutil`.
- `logview` depends on `pipeline`, `jsonutil`, `config`, `platform`, and `recorder`. It never depends on `proxy` or `translate` (`docgen` and `testkit` appear only in its `dev-dependencies`).
- `proxy` depends on `config`, `jsonutil`, `logview`, `pipeline`, `platform`, `recorder`, and `translate`. Its default feature set is empty, and `tray` enables the optional `tray-icon` dependency.

Other top-level directories and their roles:

- `assets/` holds build-time embedded inputs only. A running release binary never reads files from `assets/` on disk. The 11 files under `assets/` are:
  - `assets/config.example.json`: embedded with `include_bytes!` in `crates/config/src/state.rs`.
  - `assets/console/page.html`: embedded with `include_str!` in `crates/logview/src/page.rs`.
  - `assets/console/en_html_repl.json`: embedded with `include_str!` in `crates/logview/src/page.rs`.
  - `assets/console-doc/doc-zh.html` and `assets/console-doc/doc-en.html`: read by `docgen` to generate `crates/logview/src/doc_generated.rs`, which is committed and compiled into `logview`.
  - `assets/scripts/claude-setup.ps1`, `claude-setup.sh`, `codex-setup.ps1`, `codex-setup.sh`, `grok-setup.ps1`, and `grok-setup.sh`: embedded with `include_bytes!` in `crates/logview/src/claude.rs`, `codex.rs`, and `grok.rs`.
- `golden/` holds 29 `.jsonl` golden suites originally recorded from the Go implementation, totaling 45,261 recorded cases. Rust tests read them directly through paths such as `PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../golden/...")`. They must stay at the repository root in `golden/`. They are fixtures, **not** a license to reintroduce Go behavior that violates the red line: where a legacy `want` pinned red-line-violating output (e.g. orphan `event:` lines or non-contiguous `output_index`), update `want` and the strict test invariants together. `created_at`/`created` values in golden `want` are placeholders — `golden_translate.rs` asserts real current Unix timestamps (`now±600s`, never `0`) on actual product output first, then normalizes both sides before comparing. Never hardcode timestamps in product code to match a fixture.
- `test/smoke/` holds the live smoke scripts (`smoke.sh`, `exe-watchdog.sh`, and `tray-launch-macos.sh`) and the `config.json` fixture they stage.
- `tools/coverage/` holds the coverage manifest (`manifest.json`), per-slice map fragments (`maps/`), `merge_maps.py`, `go_test_inventory.json`, pinned asset hashes (`assets.sha256.json`), and the gate script `verify_completeness.py`.
- `tools/differential/` holds `diff_harness.py`, a diagnostic over-the-wire comparator for two proxy binaries. It is not a Go-parity acceptance gate (read "Compare two proxy binaries over HTTP" below before using its exit code).
- `docs/porting/` holds **historical, non-normative** port records: module contracts (`contracts/`), architecture notes, test plans, decision logs, TSV tables, and raw evidence files (`.log`/`.json`/`.png`/`.txt`). They contain pre-red-line Go behavior and stale instructions (`_blocked.rs` Go-fidelity recipes, non-stream keepalive, `reasoning` pin echo, envelope prefixes). Coding agents MUST NOT implement from them or revert code to match them; every `.md` there carries a non-authoritative banner and `CLAUDE.md` section 1 + current `docs/DESIGN.md`/`docs/usage.md` always win. `tools/coverage/manifest.json` / `go_test_inventory.json` string IDs stay mapped by keeping tests mapped in `maps/*.json` and updating assertions and map `notes` to red-line expectations.

### Prerequisites

- Rust stable through `rustup`, with the `rustfmt` and `clippy` components installed (`rustup component add rustfmt clippy`).
- On Windows, use the MSVC Rust toolchain (`x86_64-pc-windows-msvc`) with Visual Studio C++ Build Tools for the linker and native crates such as `ring`.
- On macOS, install Xcode Command Line Tools for `clang` and platform frameworks. `build.sh` also uses `codesign` to ad-hoc sign `Proxy429.app` and `hdiutil` is used by release CI to pack DMGs.
- On Linux, a C compiler is needed for native crates. Linux release builds are headless and do not need GTK.
- Node.js for console JavaScript syntax checks in tests. CI installs Node.js 22 (`actions/setup-node@v4`).
- Python 3.11 or newer with stdlib `tomllib` for TOML assertions and repository scripts. CI installs Python 3.12 (`actions/setup-python@v5`). The repository Python scripts use only the standard library.
- On Windows, shell and smoke tests need an MSYS shell from Git for Windows (`sh.exe` or `bash.exe`).

MSYS shell detection in `testkit` and `smoke.sh` probes candidates with `[ -d /c/Windows ]`. `testkit` also rejects paths containing `\windows\system32\` or `\windows\syswow64\`, which filters out the WSL launcher `C:\Windows\System32\bash.exe`. Full Git for Windows provides `bash.exe` and GNU `sleep` under `usr/bin`.

Minimal MinGit installations sometimes ship only `sh.exe` without GNU `sleep`. When `sleep` is absent, `smoke.sh` falls back to `powershell.exe ... Start-Sleep -Milliseconds` for fractional waits (so sub-second polling intervals stay sub-second) and to `ping -n <n+1>` for integer waits. Full Git Bash on Windows provides GNU `sleep` and is the recommended local environment. CI's `windows-latest` Git Bash environment is authoritative.

Linux `--features tray` builds pull in `tray-icon`'s Linux dependencies, including GTK, `libappindicator`, and `libxdo` crates, and need their native development packages and a GTK event loop. CI therefore runs `--features tray` proxy tests only on Windows and macOS, builds Linux headless with `bash build.sh`, and `build.sh` rejects `--tray` on Linux.

### Build artifacts and version stamping

`build.sh` and `build.ps1` write packaged files into `release/` in the repository root:

- Windows default build produces `release/proxy429.exe` as a GUI-subsystem windowless tray app with the `tray` feature enabled. `--no-tray` or `-NoTray` produces a console-subsystem binary without the tray feature.
- macOS default build produces `release/Proxy429.app`, an ad-hoc signed (`codesign -s -`) menu-bar app with `LSUIElement` set and its binary at `release/Proxy429.app/Contents/MacOS/proxy429`. With `--no-tray`, `build.sh` produces a bare headless `release/proxy429` instead.
- Linux builds produce a headless `release/proxy429`.
- Both scripts copy `mock429` (`mock429.exe` on Windows), `docgen` (`docgen.exe` on Windows), `docs/usage.md` as `release/usage.md`, and `assets/config.example.json` as `release/config.example.json` into `release/`. On macOS tray builds, `build.sh` removes the bare `release/proxy429` after copying it into `Proxy429.app`, so `mock429`, `docgen`, `usage.md`, and `config.example.json` sit next to `Proxy429.app` in `release/`.

Version stamping works through `PROXY429_VERSION`:

1. Both build scripts compute a version string before calling Cargo. On an exact `v*` tag on `HEAD` (`git describe --exact-match --tags --match 'v*' HEAD`), they set `release <tag>`. Otherwise they set `beta <short hash>-<HHMM>` using the short commit hash and current local hour and minute. `build.ps1` falls back to `dev` if Git is unavailable.
2. The scripts export `PROXY429_VERSION` and also set `P429_GUI_SUBSYSTEM=1` for tray builds and `P429_GUI_SUBSYSTEM=0` for headless builds.
3. `crates/proxy/build.rs` reads `PROXY429_VERSION`, defaulting to `dev` when you run a bare `cargo build` without that variable, and passes it to Rust as `env!("PROXY429_VERSION")`.
4. `crates/proxy/build.rs` enables `cfg(windows_gui_subsystem)` only when `CARGO_CFG_TARGET_OS` is `windows`, `PROFILE` is `release`, and `P429_GUI_SUBSYSTEM` is `1`.
5. After building, `build.sh` always runs `proxy429 --version` and checks for exact output `proxy429 <version>`. It also runs `docgen -check` on every platform. `build.ps1` always runs `release\docgen.exe -check`, and runs the `proxy429.exe --version` check only when you pass `-Check`. `docgen -check` fails the build if `crates/logview/src/doc_generated.rs` is out of date with `assets/console-doc/`.

### Continuous integration and release workflows

CI is defined in `.github/workflows/ci.yml`. It triggers on pushes to `main`, pull requests, and manual `workflow_dispatch` runs. Top-level permissions are `contents: read`. A concurrency group per ref (`ci-${{ github.ref }}`) cancels in-progress runs on new pushes.

The single job `check` uses `timeout-minutes: 60`, `fail-fast: false`, and `shell: bash` for all `run` steps. Its matrix covers `ubuntu-latest` (`x64`), `windows-latest` (`x64`), and `macos-latest` (`arm64`). Steps run in this exact order:

1. `actions/checkout@v4`
2. `Show target platform` (`echo` lines for matrix target and runner OS and arch)
3. `dtolnay/rust-toolchain@stable` with `components: clippy, rustfmt`
4. `Swatinem/rust-cache@v2`
5. `actions/setup-node@v4` with `node-version: '22'`
6. `actions/setup-python@v5` with `python-version: '3.12'`
7. `cargo fmt check` (`cargo fmt --all -- --check`, `if: matrix.os == 'ubuntu-latest'`)
8. `Cargo clippy` (`cargo clippy --workspace --all-targets --locked`, all three OSes)
9. `Cargo tests` (`cargo test --workspace --locked --no-fail-fast`, all three OSes)
10. `Cargo tray-feature proxy tests` (`cargo test -p p429-proxy --features tray --locked --no-fail-fast`, `if: matrix.os != 'ubuntu-latest'`)
11. `Repository hard-rule gate` (`python -B tools/check_repo_rules.py`, all three OSes)
12. `Coverage and asset integrity gate` (`python -B tools/coverage/verify_completeness.py`, `if: matrix.os == 'ubuntu-latest'`)
13. `build.sh` (`bash build.sh`, all three OSes)
14. `smoke test` (`bash test/smoke/smoke.sh`, all three OSes)
15. `proxycheck watchdog E2E (Windows-only)` (`bash test/smoke/exe-watchdog.sh`, `if: matrix.os == 'windows-latest'`)
16. `menu-bar tray launch E2E (macOS-only)` (`bash test/smoke/tray-launch-macos.sh`, `if: matrix.os == 'macos-latest'`)

Releases are defined in `.github/workflows/release.yml`. It triggers on tag pushes matching `tags: ['v*']` and on manual `workflow_dispatch`. Top-level permissions are `contents: read`. Only the `release` job overrides permissions to `contents: write`.

Three parallel build jobs run `bash build.sh` and `bash test/smoke/smoke.sh` after checkout, stable Rust toolchain, `Swatinem/rust-cache@v2`, Node.js 22, and Python 3.12 setup:

| Job | Runner | Extra verification and packaging | Workflow artifact |
|---|---|---|---|
| `build-windows` | `windows-latest` | Runs `bash test/smoke/exe-watchdog.sh`, then renames `release/proxy429.exe` to `release/Proxy429-windows-x64.exe` | `Proxy429-windows-x64.exe` (tray app, windowless) |
| `build-linux` | `ubuntu-latest` | Runs `tar -czf release/Proxy429-linux-x64.tar.gz -C release proxy429 usage.md config.example.json` so the executable bit survives. The tarball contains only those three files | `Proxy429-linux-x64.tar.gz` |
| `build-macos` | `macos-latest` (Apple Silicon `arm64`) | Runs `bash test/smoke/tray-launch-macos.sh`, stages `Proxy429.app` and an `Applications` symlink in `dmg-staging`, and packs a `UDZO` image with `hdiutil` | `Proxy429-macOS-AppleSilicon-arm64.dmg` |

Each build job uploads its artifact with `actions/upload-artifact@v4`. The `release` job (`publish GitHub Release`) runs only when `github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')` after all three build jobs succeed:

1. It checks out with `fetch-depth: 0` before downloading artifacts, so full tags and history exist for notes and `download-artifact` does not get wiped by checkout's default clean step.
2. It downloads artifacts with `pattern: Proxy429-*`, `merge-multiple: true`, and `path: dist`.
3. It generates `notes.md` with `git log --first-parent` between the previous `v*` tag found by `git describe --tags --abbrev=0 --match 'v*' "${cur}^"` and the current tag (plus a compare URL), a download table, a first-launch signing warning, and a Linux headless note.
4. It uses `GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}` and updates an existing release idempotently. If `gh release view "$tag" -R "$repo"` succeeds, it runs `gh release upload "$tag" dist/* --clobber -R "$repo"` and `gh release edit "$tag" --title "$tag" --notes-file notes.md -R "$repo"`. Otherwise it runs `gh release create "$tag" dist/* --title "$tag" --notes-file notes.md -R "$repo"`.

Manual `workflow_dispatch` runs execute all three build jobs and upload the three workflow artifacts for download from the Actions run page. They skip the `release` job and never create or edit a GitHub Release.

Name release tags as `vYYYY.MM.DD.N`, where `YYYY.MM.DD` is the release date and `N` starts at `1` for that day (for example `v2026.12.22.1`). This matches `tags: ['v*']` in `release.yml` and the exact-tag check in `build.sh` and `build.ps1`, so tagged builds stamp `release <tag>`. Re-pushing or re-running the release workflow for an existing tag overwrites the three assets with `--clobber` and refreshes the notes instead of failing.

## How-to guides

### Build Proxy429

Run one of these commands from the repository root:

| Command | Platform | Result |
|---|---|---|
| `bash build.sh` | Linux, macOS, Windows (Git Bash or MSYS2 bash) | Release build for the host platform in `release/`: tray app on Windows and macOS, headless binary on Linux |
| `bash build.sh --no-tray` | Linux, macOS, Windows | Headless console build (`release/proxy429` on macOS and Linux, `release/proxy429.exe` on Windows) |
| `powershell -ExecutionPolicy Bypass -File build.ps1` | Windows PowerShell | Windowless tray build `release\proxy429.exe` |
| `powershell -ExecutionPolicy Bypass -File build.ps1 -NoTray` | Windows PowerShell | Console-subsystem build without tray |
| `powershell -ExecutionPolicy Bypass -File build.ps1 -Check` | Windows PowerShell | Tray build plus `--version` output check (combine with `-NoTray` to check a console build) |

`bash build.sh --tray` explicitly requests a tray build on Windows or macOS. `build.sh` exits with an error if you pass `--tray` on Linux.

To keep Cargo's build cache outside a file-synced checkout (OneDrive, Synology Drive, or Dropbox), set `CARGO_TARGET_DIR` before running a build script. Both scripts honor it and still copy final artifacts into `./release/`:

```powershell
# Windows PowerShell
$env:CARGO_TARGET_DIR = "D:\cargo-target\proxy429"
powershell -ExecutionPolicy Bypass -File build.ps1 -Check
```

```bash
# Linux or macOS
export CARGO_TARGET_DIR="$HOME/.cache/proxy429-target"
bash build.sh
```

`build.ps1` resolves a relative `CARGO_TARGET_DIR` against the repository root. On MSYS or Git Bash, `build.sh` converts `CARGO_TARGET_DIR` with `cygpath` so native Windows Cargo receives a Windows path.

For direct Cargo cross-compilation flags and platform linker requirements, see [Rebuilding for other platforms](usage.md#rebuilding-for-other-platforms). Prefer native builds on each OS for release packages.

### Run tests and verification gates

Run these checks before you consider a change ready. CI runs most of them on every platform, with the exceptions noted below.

1. Run formatting until the check is clean. CI enforces `cargo fmt --all -- --check` only on `ubuntu-latest`, on an LF checkout.

   ```bash
   cargo fmt --all
   cargo fmt --all -- --check
   ```

   Run `cargo fmt --all` until `cargo fmt --all -- --check` passes. Some match-arm block rewrites converge on a second formatting pass.

2. Run Clippy across the workspace and all targets.

   ```bash
   cargo clippy --workspace --all-targets --locked
   ```

   CI does not pass `-D warnings` or set `RUSTFLAGS=-Dwarnings`, so existing style warnings do not fail CI. Clippy errors fail. `p429-recorder` and `p429-logview` also set `#![deny(clippy::await_holding_lock)]` in their crate roots, which fails the build on that specific lint.

3. Run the full workspace test suite.

   ```bash
   cargo test --workspace --locked
   ```

   This runs unit tests, integration tests, golden tests against the 29 files in `golden/`, and doc tests. Tests run in parallel because runtime state is per-instance (`ConfigState`, `RecorderState`, `PlatformState`, and `LogviewState` are created fresh for each test rig) instead of living in package globals.

4. On Windows and macOS, also run the tray-feature proxy tests.

   ```bash
   cargo test -p p429-proxy --features tray --locked
   ```

   This compiles the tray GUI feature and runs its tests, including `native_menu_items_carry_contract_ids` on Windows (which builds the native menu with `tray-icon`'s `muda` menu builders and asserts the Open console, refresh, quit, and per-config items carry their contract IDs) and `tray_menu_spec_carries_contract_ids` on both Windows and macOS (pure menu-spec IDs). On macOS, `native_menu_items_carry_contract_ids` is gated to Windows because `muda::Menu` requires the process main thread and Rust tests run on worker threads; real native menu construction on the main thread is covered by `test/smoke/tray-launch-macos.sh` and the real binary. Run this command on Windows or macOS only in normal development, because Linux tray compilation needs GTK, `libappindicator`, and `libxdo` system libraries.

5. Run the repository hard-rule gate.

   ```bash
   python -B tools/check_repo_rules.py
   ```

   A passing run prints `REPO RULES PASS (pure Rust, model-name prohibition intact, README facade symmetric and linked)` and exits with code 0. It checks:

   - No `.go`, `go.mod`, or `go.sum` files exist outside ignored build directories (`.git`, `target`, `target-*`, `release`, `__pycache__`, `.baseline`, `.arena`, `Temp`, and `tmp`).
   - `CLAUDE.md` contains the required prohibition and README rule markers, plus the downstream-invisibility red line, the narrow-contract non-generalization rule (`窄契约例外绝不外溢`), the historical-archive non-normative rule (`历史迁移档案绝不当现行规格`), and the restate-red-line-before-every-task workflow rule. It also requires explicit boundaries forbidding fake HTTP 200 / non-stream SSE errors and falsified stop reasons, and rejects ambiguous phrases (`优先级高于「把上游错误或截断原样如实转给下游」`, `截断漏给下游`) that could be misread as licensing such behavior.
   - All six setup scripts in `assets/scripts/` carry the verbatim Chinese and English prohibition comments, contain no BOM, use LF for `.sh`, and contain no model pin, default-model, catalog, or model-slug literals on executable lines (checked after quote-aware comment stripping, with `self_check()` proving the gate catches known bypass forms). The six `crates/logview/src/` generator files are also scanned for model slugs and catalog-key assignments on non-comment lines. Grok's runtime `[model."$id"]` table keys pass because they are variables, not string literals.
   - `crates/logview/src/` files (`claude.rs`, `codex.rs`, `grok.rs`, `scripts.rs`, `lib.rs`, and `logview.rs`) and `assets/console/page.html` keep the verbatim prohibition comment markers.
   - `README.md` has `## English` and `## 中文` sections with equal `### ` heading counts, equal capability bullet counts under `### What you get` and `### 能做什么`, no forbidden internal identifiers or measured-percentage debug stats in capability bullets, at most 216 lines, and relative Markdown `](...)` link targets that exist on disk.
   - `AGENTS.md` exists at the repository root pointing agents to `CLAUDE.md` and repeats the downstream-invisibility red line, the restate-before-task rule, and the model-name prohibition marker.
   - Every Markdown document anywhere under `docs/porting/` (including `contracts/` and `evidence/README.md`) keeps both the `HISTORICAL PORTING ARCHIVE — DO NOT IMPLEMENT FROM THIS FILE` banner and the `Current authoritative rules` precedence block, contains none of the banned historical meta-instructions (binding/standing-recipe claims, `Src Bugs Found`/`_blocked.rs` un-ignored workflow, two-key OpenAI error bodies, `http_plain_error` on model errors, clearing `tw` reasoning from `ctrl`, telling workers not to regenerate `doc_generated.rs`, etc.), and `docs/porting/README.md` / `contracts/00-common.md` keep their explicit non-normative / `NON-BINDING` precedence notes.
   - Production `crates/proxy/src/` and `crates/translate/src/` contain none of the banned red-line-violating literals (`ctrl.set_reasoning_effort(`, `ctrl.clear_reasoning_effort(`, `_guard` id suffix, `upstream ... after retries`/`upstream timeout/error:` proxy messages, or hardcoded `"created_at": 0`).
   - The four canonical docs `docs/usage.md`, `docs/DESIGN.md`, `docs/autostart-setup.md`, and `docs/windows-quickstart.md` exist, `docs/development.md` documents `--allow-legacy-diff`, and `tools/differential/diff_harness.py` keeps its red-line guards (`--allow-legacy-diff`, `target_redline_violations`, `check_step_redline`, `redline_control_pass`).

6. Run the coverage and asset integrity gate.

   ```bash
   python -B tools/coverage/verify_completeness.py
   ```

   This script runs three groups of checks:

   - Asset hashes. It walks `assets/` and checks that the exact set of 11 file paths matches the keys in `tools/coverage/assets.sha256.json` and every file's SHA-256 matches. Unpinned extra files and missing pinned files both fail. Run with `--assets-only` to check only asset hashes without invoking Cargo.
   - Manifest completeness. It merges `tools/coverage/manifest.json` and `tools/coverage/maps/*.json` with `merge_maps.py` (695 merged entries at this commit) and checks that all required Go inventory IDs and non-`go_test` IDs are present. Every entry must map to a non-empty `rust_tests` list unless you pass `--allow-pending`. `verified_skip` entries require a non-empty `notes` justification, and `go_test` entries may use `verified_skip` only when `go_baseline_skipped` is set. Every observed Go subtest in `go_subtests` must appear in `subtest_map` pointing to one or more mapped Rust test names.
   - Compiled test resolution. It runs `cargo test --workspace --locked -- --list` (which compiles test binaries) and resolves every `rust_tests` and `subtest_map` entry to exactly one compiled test. A mapped name resolves only when `rn == mapped` or `rn.endswith("::" + mapped)` matches one unique test name with total multiplicity 1 across binaries. Extra unmapped Rust tests are reported as informational only and do not fail.

   Useful flags:

   - `--run-tests` also runs `cargo test --workspace --locked` after listing tests and fails if the test run exits nonzero.
   - `--assets-only` stops after the asset hash check.
   - `--refresh-assets` rewrites `tools/coverage/assets.sha256.json` from the current files under `assets/` and exits immediately without running other checks. Run it after intentional edits under `assets/`, review the diff to `assets.sha256.json`, and then run `python -B tools/coverage/verify_completeness.py` again without the flag.

7. Build fresh release binaries, then run smoke and platform end-to-end scripts.

   Run `bash build.sh` first so the scripts test the binary you just built. All three scripts exit 0 with a `SKIP` message on operating systems they do not target (`exe-watchdog.sh` is Windows-only and `tray-launch-macos.sh` is macOS-only).

   - `bash test/smoke/smoke.sh` (all operating systems):
     - Requires ports `9099`, `18083`, and `18084` to be free before it starts.
     - Creates a scratch directory with `mktemp -d` outside the checkout under `${TMPDIR:-/tmp}` and stages `test/smoke/config.json` and `release/mock429` there. Keeping runtime files outside a Synology Drive or OneDrive checkout avoids filter-driver write races and keeps the checkout clean (`active-config.txt`, `program-settings.txt`, and `heat.json` land in the scratch directory). The scratch directory is left on disk for post-mortem inspection.
     - Launches `mock429` on port `9099` and the built proxy with `-config <staged config> -no-tray` on `18083` (Anthropic and console) and `18084` (Responses and Chat Completions). On macOS it finds the binary inside `release/Proxy429.app/Contents/MacOS/proxy429` when `release/proxy429` does not exist.
     - Raises the finished-stream cap to 60 through `/__finishedcap` so archived bodies stay queryable, then exercises chained Anthropic and Responses lineage, cache breakpoint migration, interior tail growth, session-less controls, `search_fallback` and `enhance_search` summary injection, history-quote negative controls, route `effort` pins and `compactEffort` precedence, token column values on live and cancelled streams, `vars` expansion and pattern arrays, Grok structural search and thinking levels, Grok title-refresh tools restore (`fixGrokTitleToolsMiss`), and `/v1/chat/completions` streaming and non-streaming lanes (and checks `GET /v1/models` is not a route).
     - Tests setup scripts on the live HTTP endpoints. It checks baked `.ps1` and `.sh` responses for Grok, Claude Code, and Codex (base URL and window values baked, model and catalog query parameters rejected or ignored, restore action supported, model-name prohibition text present, and bad `base` schemes rejected). It also executes functional `.sh` lifecycle runs in isolated `HOME`, `GROK_HOME`, and `CODEX_HOME` directories using an MSYS shell selected by the `[ -d /c/Windows ]` probe, covering install, rerun, restore, planted `grok models` stubs and enumeration failure, cache-friendly toggles, catalog preservation, and interactive Codex menu input. Full `.ps1` execution tests run in `cargo test -p p429-logview --locked` on Windows.

   - `bash test/smoke/exe-watchdog.sh` (Windows only):
     - Stages `mock429.exe` and config in a temporary directory outside the checkout.
     - Run A (armed path) creates a fake `reg.bat` in a temporary directory and prepends that directory to `PATH` for the proxy child process only (`PATH="$FAKE:$PATH"`), with `NO_PROXY` unset. Windows resolves `reg.bat` through `PATH` and `PATHEXT`. The fake `reg.bat` reports `ProxyEnable=1` and a proxy server without a loopback override. The script checks that the Status tab data shows the loopback-hijack note (`hijackRisk`) rather than a red error banner, and that `POST /__hijackdismiss` clears it for the current run without writing to disk.
     - Run B (quiet path) runs with the real registry and checks that the watchdog stays quiet when user `NO_PROXY` covers loopback or no system proxy is enabled.

   - `bash test/smoke/tray-launch-macos.sh` (macOS only):
     - Writes a config in a temp directory using ports `18093` and `18094` and launches `release/Proxy429.app/Contents/MacOS/proxy429` without `-no-tray`.
     - Asserts the process stays alive while polling `http://127.0.0.1:18093/__logs/data`, stays alive through an additional 5 seconds of AppKit run loop, returns JSON containing `"version"` from `/__logs/data`, and logs no `[tray] failed` message in the response or process log. This catches tray initialization bugs that would otherwise shut the server down.

### Compare two proxy binaries over HTTP

> **Red-line rule first**: `tools/differential/diff_harness.py` is a diagnostic over-the-wire comparator, **never a red-line acceptance oracle**. The last Go release `v2026.12.22.1` (`5393383`) predates the downstream-invisibility red line and intentionally differs from current Rust on: non-stream retry handling (Go emitted `200 text/event-stream` keepalive and hardcoded `overloaded_error` where current Rust returns real HTTP status + `application/json` error JSON, or silent non-stream success), typed in-stream errors (`rate_limit_error` preserved rather than rewritten to `overloaded_error`), `model` write-back and client-original `reasoning` echo, prefix-free IDs and bare base64url `encrypted_content`, built-in upstream `max_tokens`/`max_output_tokens` lift and client `max_output_tokens` echo, and contiguous `output_index` values. **Never modify current Rust to make `total_diffs == 0` against Go.**

`tools/differential/diff_harness.py` is a pure Python standard-library script comparing a `--reference` binary and a `--target` binary over real HTTP (or a binary against itself in `--self-test` mode). For each selected scenario it starts fresh scripted mock upstreams on local ports, runs each binary with `-config <file> -no-tray`, sends the scenario's client requests, and compares through `diff_values`:

- `normalize_response` keeps `status` and `is_sse` (`"text/event-stream" in content_type`), each SSE event's `event` name and parsed `data` (or raw string, keeping `"[DONE]"` verbatim), parsed JSON bodies, and `body_len`/`body_sha` for other bodies.
- `normalize_json` drops keys in `VOLATILE_KEYS` (`first_byte_ms`, `duration_ms`, `created_at`, `created`, `ts`, etc.) plus `version` only **for cross-run comparison after timestamp validation** (see next bullet). String values substitute temp dir, listener ports, and upstream URL tokens (`TMP_DIR`, `MAIN_ADDR`, `RESP_ADDR`, `UPSTREAM_URL`).
- **Live timestamp validation before normalization**: `check_step_redline` inspects every downstream JSON body and SSE `data` JSON for `created_at`/`created` fields and asserts each is a real current Unix timestamp within ±600s of now and never `0` before `normalize_json` strips them. A binary emitting hardcoded `created_at: 0` fails immediately even if reference vs target diff is 0.
- **Target red-line invariant checks** (`check_step_redline`): every model API request in a scenario that omitted `stream: true` is checked to never receive HTTP 200 `text/event-stream`. JSON and SSE `data` payloads on `--target` are also checked for forbidden output markers (`p429-ant-thinking-v1:`/`p429-ant-search-v2:` in `encrypted_content`, `resp_p429`/`chatcmpl-p429`/`msg_proxy429` brand IDs, `response.completed` wrapping `status:"incomplete"`, `response.failed` using Anthropic `rate_limit_error` as `error.code`). These run on `--target` in every mode and are recorded in report `target_redline_violations`.

Flags (from `argparse` in `main()`):

| Flag | Meaning |
|---|---|
| `--reference <path>` | Reference proxy binary path (required in all modes; must exist on disk) |
| `--target <path>` | Target proxy binary path (required unless `--self-test`; must exist when given) |
| `--scenarios <name> [<name> ...]` | Run only scenarios with these exact names |
| `--report <path>` | Write JSON report (per-scenario diff counts/messages, `target_redline_violations`, self-test control flags) |
| `--self-test` | Compare `--reference` against itself plus positive/negative controls (does not need `--target`) |
| `--allow-legacy-diff` | Do not require `total_diffs == 0` (useful when `--reference` is pre-red-line Go `v2026.12.22.1`); **still exits 1 if any `target_redline_violations` are found** |

Exit codes:
- Normal mode: exit 0 iff (`total_diffs == 0` or `--allow-legacy-diff` was passed) AND `target_redline_violations` is empty; otherwise exit 1.
- `--self-test`: exit 0 iff all controls pass and `target_redline_violations` is empty — negative control (`reference` vs `reference` yields `total_diffs == 0`), positive control (`max_retries` altered to `0` on `retry_429_then_ok` yields `>0` diffs), and red-line detector controls (`check_step_redline` and timestamp validation demonstrably reject synthetic non-stream 200 SSE keepalive, `created_at: 0` / `created: 0`, `response.completed` with `status:"incomplete"`, `response.failed` with `code:"rate_limit_error"`, and brand-prefixed `encrypted_content`/IDs, and accept a clean control). The synthetic red-line detector controls are unit-level checks on synthetic response objects; also note `check_step_redline` runs on every `--target` scenario response (in `--self-test` mode target = `--reference`).

Recommended uses:
- Self-test the harness (`python -B tools/differential/diff_harness.py --self-test --reference ./release/proxy429.exe --report ./tmp/selftest-report.json`).
- Compare two builds of **current** Rust (e.g. before and after a refactor expected to preserve wire behavior) with default strict `total_diffs == 0` mode.
- When inventorying differences against historical Go `v2026.12.22.1`, pass `--allow-legacy-diff` and triage every reported diff: red-line-driven differences are expected and must stay in current Rust; only unexpected divergences on non-red-line behavior warrant investigation.

`diff_harness.py` always starts each binary with `-no-tray`, so a default Windows tray `proxy429.exe` works as `--target` too. To run a subset of scenarios against an older reference while still enforcing red-line invariants on the target:

```powershell
python -B tools/differential/diff_harness.py --allow-legacy-diff --reference ./tmp/ref/Proxy429-windows-x64.exe --target ./release/proxy429.exe --scenarios retry_429_then_ok responses_to_anthropic_stream --report ./tmp/diff-subset.json
```

### Edit embedded console assets

Assets under `assets/` are pinned by SHA-256 in `tools/coverage/assets.sha256.json`. After any intentional edit to a file under `assets/`, run:

```bash
python -B tools/coverage/verify_completeness.py --refresh-assets
```

Then review the change to `assets.sha256.json` and run `python -B tools/coverage/verify_completeness.py` without `--refresh-assets` to confirm the pins match. Because scripts, page HTML, and the config template are embedded into the binaries at compile time, rebuild with `cargo build` or `bash build.sh` before testing runtime behavior. Rebuilding also runs `docgen -check` when you use `build.sh` or `build.ps1`.

#### Console page

Edit `assets/console/page.html` for the Chinese source page and update `assets/console/en_html_repl.json` for English replacement pairs.

- `page.html` is included directly as `LOG_VIEWER_HTML`. `en_html_repl.json` holds 279 `[key, value]` string pairs loaded at startup for English rendering.
- Keep replacement keys and values in sync with the page strings. Tests assert that the rendered English page contains no Han characters outside the explicit exemptions in `crates/logview/tests/support/mod.rs`, has `<html lang="en">` and the English title and tab labels, and has matching single-quote counts between key and value for replacements inside `<script>` blocks.
- Tests extract the English script blocks and run `node --check` on them, so syntax errors in JavaScript fail `cargo test -p p429-logview --locked`.
- No code generation step is needed for `page.html` or `en_html_repl.json`. Run `cargo test -p p429-logview --locked` and refresh asset pins with `--refresh-assets`.

#### Console usage document

The web console's Docs button renders two HTML fragments. Edit only these canonical source files:

- `assets/console-doc/doc-zh.html`
- `assets/console-doc/doc-en.html`

Never edit `crates/logview/src/doc_generated.rs` by hand. Its first line is `// @generated by docgen from assets/console-doc fragments; do not edit.` and `docgen -check` fails the build when it differs from the fragments.

Format and test rules to preserve:

- Keep the docs browser wrapper (`docHead`, `docTitle`, `docSearch`, `docSearchInfo`, close button, `docNav`, `docBody`, and `docNoResult`) intact. Tests also check for at least 3 `<pre data-copy="` copyable blocks in each language.
- Keep sections in the form `<section class="docSec" id="..." data-group="...">...</section>`. Both fragments must have the same number of sections (at least 10) and matching unique `id` values in the same order. Each language's `<h3>` count must equal the section count (one `<h3>` per section).
- Keep group boundaries aligned through `data-group`. `group_shape` records the size of each run of consecutive sections with the same `data-group` value and asserts the two vectors of run sizes are equal. The labels themselves are localized: `doc-zh.html` uses Chinese labels such as `开始使用` and `配置与路由`, while `doc-en.html` uses `Getting Started` and `Config &amp; Routing`. Keep each section in its matching group so both group runs and section order stay aligned.
- Keep Han characters out of `doc-en.html` (`\p{Han}` must not match, and tests also check `\u4e00` to `\u9fff`).
- `test_doc_covers_config_example_keys` walks every key in `assets/config.example.json` (recursing through nested objects and arrays, and skipping recursion into `vars`) and requires `<tr><td><code>key</code></td>` to appear verbatim in both fragments.
- `docgen` strips a leading UTF-8 BOM, normalizes `\r\n` to `\n`, rejects any remaining lone `\r`, requires at least one `<section class="docSec"`, and trims trailing newlines.
- Backticks are allowed in fragments. `docgen` embeds each fragment in a Rust raw string (`r#"..."#` or with more `#` characters when needed) and automatically chooses a `#` delimiter count that does not collide with `"<hashes>` in the text.

After editing fragments, regenerate and verify:

```bash
cargo run -p p429-docgen --bin docgen
cargo run -p p429-docgen --bin docgen -- -check
cargo test -p p429-docgen --locked
cargo test -p p429-logview --locked
python -B tools/coverage/verify_completeness.py --refresh-assets
python -B tools/coverage/verify_completeness.py
```

After `bash build.sh` or `build.ps1`, you can also check sync without Cargo using `release/docgen -check` (Windows: `release\docgen.exe -check`). Commit both the fragment edits and the regenerated `crates/logview/src/doc_generated.rs`.

#### Setup scripts

The standalone setup scripts live in `assets/scripts/`:

- `claude-setup.ps1` and `claude-setup.sh`
- `codex-setup.ps1` and `codex-setup.sh`
- `grok-setup.ps1` and `grok-setup.sh`

Rules for editing them:

- Keep `.ps1` and `.sh` variants for each client functionally identical (`CLAUDE.md` hard rule).
- Use LF line endings and no UTF-8 BOM. Keep every executable line pure ASCII. `assert_pure_ascii` in `crates/logview/tests/support/mod.rs` rejects bytes `>= 0x80` on any line whose trimmed content does not start with `#`. Non-ASCII text such as the Chinese prohibition sentence belongs only on `#` comment lines.
- Keep the verbatim model-name prohibition comments (`严禁把模型名字显式写到编程工具的配置里！` and `NEVER write any model name explicitly into a coding tool's configuration.`) in every script, in the console generator code, and in `crates/logview/src/` files listed by `check_repo_rules.py`.
- Keep scripts connectivity-only: provider ID, `base_url`, `wire_api`, auth placeholder, context-window and auto-compact keys, and capability flags such as `supports_standalone_web_search = true` and `web_search = "live"`. Never write model pins, default models, `model_catalog_json`, or model lists. The sole exception is Grok Build's `[model."<id>"]` context-window tables whose keys are read at install time from `grok models`, with no model name literal in the script.
- Preserve the template anchors that `crates/logview/src/{claude,codex,grok}.rs` replace at bake time. Tests assert each anchor string in `CODEX_PS1_ANCHORS`, `CODEX_SH_ANCHORS`, and the Claude and Grok equivalents appears exactly once in its template (for example `BAKED_BASE_URL=''` in `.sh` and `$BAKED_BASE_URL = ''` in `.ps1`).
- Keep `assets/console/page.html` containing both prohibition comments (`严禁把模型名字显式写到编程工具的配置里！` and `NEVER write any model name explicitly into a coding tool's configuration.`) if you touch page script-generation UI.

Validate and refresh pins:

```bash
cargo test -p p429-logview --locked
python -B tools/check_repo_rules.py
python -B tools/coverage/verify_completeness.py --refresh-assets
python -B tools/coverage/verify_completeness.py
```

On Windows, `cargo test -p p429-logview --locked` runs real `powershell.exe` and MSYS `sh.exe` lifecycle tests against isolated environments. `.ps1` lifecycle tests skip with a notice on Linux and macOS, while `.sh` lifecycle tests run through MSYS `sh` on Windows and native `bash` or `sh` on Linux and macOS. Run the suite on Windows (locally or in CI) when you change `.ps1` scripts.

#### Example configuration

`assets/config.example.json` is the embedded config template used to create a user's default config and to serve defaults to the console.

Adding, renaming, or removing a top-level or nested key (outside `vars`) also requires:

1. Updating `crates/config` types, defaults, validation, and `lazyApply` handling where applicable.
2. Adding or updating `<tr><td><code>key</code></td>` rows in both `assets/console-doc/doc-zh.html` and `assets/console-doc/doc-en.html`.
3. Regenerating `crates/logview/src/doc_generated.rs` with `cargo run -p p429-docgen --bin docgen`.
4. Running `cargo test --workspace --locked` (config and doc tests check key coverage and template validity), refreshing pins with `python -B tools/coverage/verify_completeness.py --refresh-assets`, and running `python -B tools/coverage/verify_completeness.py`.

### Use a local crates registry mirror in China

`.cargo/config.toml` is ignored by Git through `/.cargo/config.toml` in `.gitignore`. Do not commit a crates mirror configuration. Leaving `.cargo/config.toml` absent on CI runners and default clones makes Cargo use `crates.io` directly.

If you are building from mainland China and `crates.io` downloads are slow, create an untracked `.cargo/config.toml` in your local checkout with:

```toml
[source.crates-io]
replace-with = "rsproxy-sparse"

[source.rsproxy-sparse]
registry = "sparse+https://rsproxy.cn/index/"

[net]
git-fetch-with-cli = true
retry = 10
```

This changes only the Cargo package registry download source for your local checkout. It does not change `Cargo.lock` package versions, proxy routing, or any client configuration. Delete `.cargo/config.toml` if you want to test fetching directly from `crates.io` the way CI does.
