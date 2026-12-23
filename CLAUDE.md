# CLAUDE.md - Proxy429

## 硬性规则（最高优先级，任何改动都不得违反）

**严禁把模型名字显式写到编程工具的配置里！**

NEVER write any model name explicitly into a coding tool's configuration.

- The coding tool (Codex, Claude Code, Grok Build, ...) must keep its OWN
  built-in model names. They are fully native: no model pin, no default model,
  no model catalog (`model_catalog_json`, `proxy429-models.json`, ...), no
  renamed slug, no hardcoded model list may be written into any configuration
  file, environment variable or generated setup artifact.
- Setup scripts (web console downloads and the standalone variants in
  `assets/scripts/`) may configure connectivity only: provider id,
  `base_url`, `wire_api`, auth placeholder, context-window / auto-compact keys,
  and capability flags such as `supports_standalone_web_search = true`,
  `web_search = "live"`, and `standalone_web_search = true` under `[features]`.
- Internet access is enabled through configuration, never by naming models.
  For Codex this means those capability switches above; the client then exposes
  its own `web.run` tool, which calls this proxy's `/alpha/search` endpoint.
- This prohibition is also written verbatim into every setup script and into
  the console code that generates or serves those scripts. Keep it there.
- Grok Build's `[model."<id>"]` context-window tables are the only exception:
  the ids are read from the installed Grok itself at install time and are used
  solely as table keys for window settings. No model name literal may live in
  the script.

## 文档分工（硬性）

**README.md 是门面，不是开发文档。**

- README 只写：项目定位与 tagline、Quick Start、下载与首次启动提示、能力概览
  （每条一行，讲用户能感知的结果）、截图、文档索引、构建一句、缘起、致谢、贡献、
  许可证。
- 新功能的行为细节一律写进 `docs/usage.md`（配置项与开关）或 `docs/DESIGN.md`
  （实现、协议细节、实测数据）。禁止把它们塞进 README 的能力列表。
- 改 README 时必须同步增删：新增一条能力就要删掉同类的旧条目或改写它，
  不许只加不删。提交前核对行数没有净增长，除非确实是新增了一整节。
- 中英两节结构必须对称：一侧增删条目，另一侧同步。
- 判断标准：如果一句话里出现函数名、字段路径、日志标签、协议内部结构、
  或者「实测 99.9% → 3.6%」这类调试数据，它就不属于 README。

## Project notes

- Rust proxy for OpenAI Responses / Anthropic Messages / Grok traffic. Implementation
  lives in the Cargo workspace (`crates/`). Behavioral design is in `docs/DESIGN.md`,
  config keys are in `docs/usage.md`, and contributor build and test details are in
  `docs/development.md`.
- Build with `bash build.sh` (Windows PowerShell:
  `powershell -ExecutionPolicy Bypass -File build.ps1 -Check`). Run `build.sh` before
  `bash test/smoke/smoke.sh` so smoke and the watchdog test a fresh binary. Both
  `build.sh` and `build.ps1` honor `CARGO_TARGET_DIR`, which helps keep `target/` out of
  file-synced folders.
- Before committing, run:
  - `cargo fmt --all` (CI runs `cargo fmt --all -- --check` on Linux)
  - `cargo clippy --workspace --all-targets --locked` (warnings are non-blocking, errors fail)
  - `cargo test --workspace --locked`
  - `cargo test -p p429-proxy --features tray --locked` (Windows and macOS tray tests)
  - `python -B tools/check_repo_rules.py`
  - `python -B tools/coverage/verify_completeness.py`
  - `bash test/smoke/smoke.sh` after `bash build.sh` (Windows CI also runs
    `bash test/smoke/exe-watchdog.sh`, and macOS CI runs `bash test/smoke/tray-launch-macos.sh`)
- Console doc fragments live in `assets/console-doc/doc-zh.html` and
  `assets/console-doc/doc-en.html` (canonical, only copy). Regenerate embedded
  `crates/logview/src/doc_generated.rs` with `cargo run -p p429-docgen --bin docgen`.
  Check sync with `cargo run -p p429-docgen --bin docgen -- -check` or
  `release/docgen -check`. After intentional edits to files under `assets/`, run
  `python -B tools/coverage/verify_completeness.py --refresh-assets` to refresh asset pins.
- The setup scripts must stay functionally identical between `.ps1` and `.sh`.
- `main` is pure Rust. Never reintroduce Go sources (`*.go`, `go.mod`, `go.sum`) on `main`.
  The last Go commit (`5393383`) is kept on the remote tag `v2026.12.22.1` (and on the
  local branch `go-final` when present).
- `.cargo/config.toml` is gitignored and not committed, so CI uses crates.io directly.
  For a faster local mirror in China, `docs/development.md` shows an optional local
  `.cargo/config.toml` snippet.
