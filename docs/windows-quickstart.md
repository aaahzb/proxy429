# Windows Quickstart

Proxy429 on Windows runs as a tray app with **no console window**. Status, logs, and config all live in the local web console.

## 1. Prepare the files

Put these files in one directory, e.g. `C:\RUN_Utility\Proxy429\`:

- `proxy429.exe`
- `config.json` (renamed from `config.example.json`, with your real API keys filled in)
- `windows-quickstart.md` (this file, for reference)

## 2. Configure `config.json`

Copy `config.example.json` to `config.json` and replace the placeholder API keys with your own:

- `upstream`: the default upstream, e.g. a Volcano/ARK address
- `routes[].api`: each routed model's upstream key
- `classifier_route.api`, `fast_route.api`, `multimodal_fallback.api`, `search_fallback.api`: the fallback routes' keys
- `search_fallback` with `"summary_mode": true` (legacy switch, superseded by `claudeSearchSummary`): injects a summary instruction into standalone search sub-agent requests (those whose final user message opens with `Perform a web search for the query`) so the search upstream searches and summarizes in a single request. Summary verbosity is controlled by `summary_level` (`low`/`mid`/`high`/`max`, default `low`). See "Search summary injection (standalone search sub-agent requests)" in [DESIGN.md](DESIGN.md).
- A `routes[]` entry can also set `"enhance_search": {...}` (or `claudeSearchSummary`/`claudeSearchThinking` directly) to enable **enhanced search**: on a search-capable route, standalone search sub-agent requests keep going to that route's own upstream, with the summary instruction injected and thinking rewritten per the route's settings. See "Enhanced search (enhance_search inside routes)" in [DESIGN.md](DESIGN.md).

Quick reference for common fields:

| Field | Description |
|------|------|
| `listen` | listen address, default `127.0.0.1:8080` (the forwarding channel is always localhost-only) |
| `log_file` | log file path; set `"proxy.log"` first for easier troubleshooting |
| `ping_interval_s` | Retry-wait SSE ping interval for streaming (`stream: true`) requests only, default `5`; non-streaming requests get no keep-alive and receive upstream's real HTTP status and error body when retries are exhausted |
| `max_retries` | maximum retries, default `5` |
| `retry_status_codes` | status codes that trigger a retry; the example config lists `[429, 500, 502, 503, 504]`; when omitted, nothing is retried by status code alone |

The config can also be edited live on the web console's 「配置」 (Config) tab after startup.

### Multiple config files

Multiple configs can sit in the same directory (e.g. `config.json`, `config-work.json`), switchable anytime and effective immediately. In-flight requests aren't interrupted (they finish on the old config):

- **Tray**: right-click the icon -> the 「切换配置」 (switch config) submenu lists all `.json` files, the current one ticked; clicking switches instantly. Web-side switches/creates/deletes/renames refresh the tick and list instantly too. 「刷新列表」 (refresh list) rebuilds the menu manually after you drop config files into the directory directly.
- **Web**: switch via the config-area dropdown; 「新建」 (New) creates from `config.example.json` as a blank template and switches to it; 「重命名」 (Rename) / 「删除」 (Delete) require typing the file name (delete double-confirms; the currently active config can't be deleted).
- **Status page**: the current config file name shows on the right of the status-light row; each in-flight stream row carries a status light (🟢 forwarding / 🟡 waiting / ⚪ request).

The config directory follows the startup resolution order: `config.json` in the current directory takes priority, otherwise `%AppData%\proxy429\`. Keep all configs in that one directory.

## 3. Start

Double-click `proxy429.exe`; a status-light icon appears in the system tray:

- ⚪ grey = idle
- 🟡 yellow = request sent, awaiting upstream response
- 🟢 green = streaming forward

Right-click the tray icon -> **「查看日志」 (Open console)**; the browser opens:

```
http://127.0.0.1:8080/__logs
```

> No tray icon? Add `"log_file": "proxy.log"` to `config.json`, restart, and read the startup log in `proxy.log`.

## 4. Point Claude Code at the proxy

In the terminal that starts Claude Code:

```cmd
set ANTHROPIC_BASE_URL=http://127.0.0.1:8080
set ANTHROPIC_AUTH_TOKEN=your-api-key
claude
```

Notes:

- It must be the same terminal that starts `claude`.
- If `routes` already sets `api`, `ANTHROPIC_AUTH_TOKEN` can be any non-empty string; the proxy overrides it with the route's key.
- Upstreams that only accept `Authorization: Bearer` (like ARK) require `ANTHROPIC_AUTH_TOKEN`, not `ANTHROPIC_API_KEY`.

## 5. Quit

Right-click the tray icon -> **「退出代理」 (Quit proxy)**.

Closing the browser tab does **not** quit the proxy; it merely hides the web console.

## 6. Troubleshooting

| Symptom | Fix |
|------|------|
| No tray icon | Add `"log_file": "proxy.log"`, restart, read `proxy.log` |
| Web console won't open | Check whether the `listen` port is occupied; changing the port requires a proxy restart |
| Claude Code reports API error | Check the 429 retry logs on the web console's 「日志」 (Logs) tab; check `ANTHROPIC_BASE_URL` is set correctly |
| Want to keep logs | Set `"log_file": "proxy.log"` in the config; by default only 500 lines are kept in memory for the web page |

## 7. Rebuilding

You need the Rust toolchain (`cargo` and the MSVC build tools) installed. In the project root (the level containing `Cargo.toml`):

```powershell
# PowerShell
.\build.ps1
```
```bash
# Git Bash / MSYS
bash build.sh
```

The Windows tray artifact is `release/proxy429.exe`. By default both scripts build the windowless GUI-subsystem app with `--features tray` (`P429_GUI_SUBSYSTEM=1` in `crates/proxy/build.rs`). Pass `-NoTray` (`build.ps1`) or `--no-tray` (`build.sh`) for the console-subsystem variant, and `-Check` (`build.ps1 -Check`) to also assert `--version` matches the stamp.

The build scripts also place `mock429.exe`, `docgen.exe`, `usage.md` (from `docs/usage.md`), and `config.example.json` (from `assets/config.example.json`) into `release/`, and run `docgen -check`.

Full config documentation, routing rules, and the 429 keepalive mechanism are in [DESIGN.md](DESIGN.md). Contributor build, lint, and test commands are in [development.md](development.md).
