# Proxy429 (Rust)

A Rust reimplementation of [Proxy429](../../README-go-original.md) — a local LLM API proxy for Claude Code,
Codex CLI, Grok Build, and compatible Anthropic/OpenAI clients, with retries, routing, protocol translation
(Anthropic Messages ⇄ OpenAI Responses / Chat Completions), search fallback, and a local web console.

The Go original is kept at `README-go-original.md` for reference; the Rust workspace produces the same three
binaries:

| Binary | Crate | Purpose |
|---|---|---|
| `proxy429` | `crates/proxy` | The proxy server + web console (`/__logs`) |
| `mock429` | `crates/mock429` | Mock upstream on `:9099` used by the smoke suite |
| `docgen` | `crates/docgen` | Generates the embedded console doc page; `docgen -check` verifies it is in sync |

## Workspace layout

```
crates/jsonutil    Go-compatible JSON scanning/encoding helpers
crates/config      config parsing, salvage, effective values, lazy-apply, observable state
crates/platform    OS language, proxy-hijack watchdog, startup failure dialogs
crates/pipeline    shared request/response types, response control, byte sinks
crates/translate   Anthropic ⇄ OpenAI Responses / Chat Completions, DSML, search envelopes
crates/recorder    flight recording, stats, heatmap, SSE/tool parsers, lineage archive
crates/logview     web console, config API, setup-script generation/baking
crates/proxy       proxy pipeline, retries, forwarding, search guard, tray, binary entry
crates/mock429     mock upstream binary
crates/docgen      doc generator binary
crates/testkit     cross-platform test helpers (temp dirs, mock upstreams, shell/script harness)
golden/            29 golden suites (45,261 records) recorded from the Go implementation
assets/            pinned console/doc/script/smoke assets (SHA256-checked)
tools/coverage/    manifest, per-fragment test maps and the completeness gate
tools/differential/ over-the-wire differential harness (Go reference binary vs Rust binary)
test/smoke/        end-to-end smoke suite for the built binaries
```

## Build

Requirements: Rust (stable, MSVC on Windows), and on Windows the Git for Windows shell (`bash`) so scripts and
smoke tests can run.

```bash
# Windows (PowerShell): default = windowless tray app (same as the Go -H=windowsgui build)
powershell -ExecutionPolicy Bypass -File build.ps1
powershell -ExecutionPolicy Bypass -File build.ps1 -NoTray    # headless console build
powershell -ExecutionPolicy Bypass -File build.ps1 -Check     # also runs `proxy429 --version`

# Cross-platform (bash; on Windows run from Git Bash)
bash build.sh              # Windows: tray app; Linux/macOS: headless proxy
bash build.sh --no-tray    # headless everywhere
bash build.sh --tray       # include the tray GUI on Linux/macOS (experimental; Linux needs libgtk-3-dev)
```

Artifacts land in `release/` (`proxy429`, `mock429`, `docgen`, `config.example.json`, `usage.md`).
Version stamps follow the Go convention: `release <tag>` on an exact tag, else `beta <hash>-<HHMM>`.

Platform notes:

- **Windows** — the default build is a GUI-subsystem executable with the status-light system tray icon
  (grey idle / yellow waiting / green streaming / red config problem) and menu (open console, switch config,
  quit). `-no-tray` (flag) or `-NoTray` (build) gives the console variant.
- **Linux** — headless by default. Pass the runtime `-no-tray` flag or omit it; the proxy and web console work
  the same. `bash build.sh --tray` additionally compiles the tray GUI when `libgtk-3-dev` and an
  `appindicator` library are present.
- **macOS** — headless binary; the startup-failure dialog uses `osascript` like the Go build.

## Run

```bash
release/proxy429 -config config.json      # Windows: release\proxy429.exe -config config.json
```

Flags: `-config <path>`, `-no-tray`, `-version`, `-h`. Default listen `127.0.0.1:8080` (console at
`/__logs`), optional `responses_listen` (default `127.0.0.1:8081`) for OpenAI Responses / Chat Completions.

## Test

```bash
cargo test --workspace --locked                     # all crate + golden + integration tests
python tools/coverage/verify_completeness.py --run-tests   # coverage gate: 695 manifest IDs + 19 asset hashes
bash test/smoke/smoke.sh                            # real-binary end-to-end smoke suite (after build.sh)
python tools/differential/diff_harness.py --target release/proxy429.exe  # optional Go-vs-Rust diff (needs .baseline/ref-bin)
```

- The logview `.sh` lifecycle tests run against Git Bash (Windows) or the native POSIX shell (Linux/macOS);
  the `.ps1` lifecycle tests run on Windows only and print a skip notice elsewhere (same as the Go suite).
- Node.js and Python 3.11+ (`tomllib`) are required by the console JavaScript and TOML assertions.

## CI/CD

- `.github/workflows/ci.yml` — on every push to `main` and every PR: `cargo test --workspace --locked`,
  `cargo clippy --workspace --all-targets --locked`, `bash build.sh`, `bash test/smoke/smoke.sh` on
  `ubuntu-latest` (x64), `windows-latest` (x64) and `macos-latest` (arm64).
- `.github/workflows/release.yml` — on `v*` tags: builds the three platform artifacts in parallel and publishes a
  GitHub Release with git-log notes:
  `Proxy429-windows-x64.exe`, `Proxy429-linux-x64.tar.gz`, `Proxy429-macOS-AppleSilicon-arm64.tar.gz`.

## License

[MIT](LICENSE)
