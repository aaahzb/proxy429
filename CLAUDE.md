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
  `internal/logview/scripts/`) may configure connectivity only: provider id,
  `base_url`, `wire_api`, auth placeholder, context-window / auto-compact keys,
  and capability flags such as `supports_standalone_web_search = true` plus
  `web_search = "live"`.
- Internet access is enabled through configuration, never by naming models.
  For Codex this means the provider capability above; the client then exposes
  its own web search tool, which calls this proxy's `/alpha/search` endpoint.
- This prohibition is also written verbatim into every setup script and into
  the console code that generates or serves those scripts. Keep it there.
- Grok Build's `[model."<id>"]` context-window tables are the only exception:
  the ids are read from the installed Grok itself at install time and are used
  solely as table keys for window settings. No model name literal may live in
  the script.

## Project notes

- Go proxy for OpenAI Responses / Anthropic Messages / Grok traffic; see
  `docs/DESIGN.md` and `docs/usage.md`.
- Build/test: `bash build.sh`, `go test ./...`, `bash test/smoke/smoke.sh`
  (run `build.sh` first on Windows/MSYS so smoke and the exe-watchdog use a
  fresh binary).
- The setup scripts must stay functionally identical between `.ps1` and `.sh`.
- Run `gofmt`, `go vet ./...` and the full test suite before committing.
