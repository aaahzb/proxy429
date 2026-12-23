<div align="center">

# Proxy429

**See What Your AI Agents Are Actually Doing.**  
**实时看见 AI Agent 正在做什么。**

Inspect live model requests and responses, explore captured payloads, and monitor token usage, cache hits, retries, and latency in a local web console.

在本地网页控制台中实时查看模型请求与响应，检查捕获的载荷，并监控 Token、缓存命中、重试和延迟。

[![CI](https://github.com/aaahzb/proxy429/actions/workflows/ci.yml/badge.svg)](https://github.com/aaahzb/proxy429/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/aaahzb/proxy429)](https://github.com/aaahzb/proxy429/releases)
[![License](https://img.shields.io/github/license/aaahzb/proxy429)](LICENSE)

[English](#english) | [中文](#中文)

</div>

---

## English

Proxy429 is a local LLM API proxy for Claude Code, Codex CLI, Grok Build, and compatible OpenAI/Anthropic API clients. It retries requests through transient upstream failures, routes and translates between API formats, and shows the traffic between your agent and its model provider in a local web console.

![Proxy429 status page showing live traffic statistics and activity](docs/screenshot-status.jpg)

### Quick Start

1. **Download and launch** the release for your operating system. Proxy429 creates its configuration file on first launch.
2. **Point your client at the proxy:**
   - Claude Code: `http://127.0.0.1:8080`
   - Codex CLI / Grok Build (Responses + Chat Completions APIs): `http://127.0.0.1:8081`

   The Config tab generates setup commands for Codex, Grok Build, and Claude Code from the current configuration.
3. **Inspect traffic** at `http://127.0.0.1:8080/__logs`.

### What you get

- **Automatic retries.** Configured status codes (429, 5xx) retry with exponential backoff; rate-limit errors that arrive inside an HTTP 200 stream retry too.
- **Routing that fits real work.** Match models by pattern, remap names, and give classifier, fast-mode, multimodal, and search-fallback traffic their own upstreams.
- **Protocol translation.** OpenAI Responses and Chat Completions requests reach Anthropic upstreams with tool calls, thinking, and image content intact.
- **Live, honest numbers.** Token and byte counts, cache-hit rates, first-token latency, throughput, and a 48-hour heatmap.
- **Full payload inspection.** Read in-flight output as text or raw SSE, browse completed bodies in a JSON tree, and download them for offline debugging.
- **One-click client setup** for Codex, Grok Build, and Claude Code in a bilingual Chinese/English console, running from the system tray on Windows and the menu bar on macOS, with a headless web-console mode on Linux.

Captured payloads show what crossed the proxy; parent/child attribution between subagents appears only when the captured request itself carries it.

### Download

| Platform | Release asset |
|---|---|
| Windows x64 | `Proxy429-windows-x64.exe` |
| Linux x64 | `Proxy429-linux-x64.tar.gz` |
| macOS Apple Silicon (arm64) | `Proxy429-macOS-AppleSilicon-arm64.dmg` |

> [!WARNING]
> **macOS first launch:** Proxy429 is ad-hoc signed and not notarized with an Apple Developer ID, so Gatekeeper may block the first launch. Open **System Settings → Privacy & Security**, find the Proxy429 message, and choose **Open Anyway**; or run `xattr -d com.apple.quarantine /Applications/Proxy429.app`. The warning may return after an update. On Windows, SmartScreen may warn because the executable is unsigned.

### Screenshots

<details>
<summary><strong>Stream viewer.</strong> Live streams and completed payloads</summary>

![Stream viewer](docs/screenshot-stream.jpg)

</details>

<details>
<summary><strong>Cache hits.</strong> Hit rates and cache lifetimes by model</summary>

![Cache-hit details](docs/screenshot-cache.jpg)

</details>

<details>
<summary><strong>Request log.</strong> Routing, retries, and timing</summary>

![Request log](docs/screenshot-logs.jpg)

</details>

<details>
<summary><strong>Configuration.</strong> Profiles and generated setup commands</summary>

![Configuration](docs/screenshot-config.jpg)

</details>

### Documentation

- [Usage Guide](docs/usage.md) — every configuration key and behavior switch
- [Design and Architecture](docs/DESIGN.md) — how the translation, routing, and caching work
- [Windows Quick Start](docs/windows-quickstart.md)
- [Autostart Setup](docs/autostart-setup.md)

### Build from Source

Run `bash build.sh` (Windows PowerShell can also run `powershell -ExecutionPolicy Bypass -File build.ps1`). Artifacts land in `release/`, and [Usage Guide](docs/usage.md#rebuilding-for-other-platforms) covers builds for other platforms.

### Motivation

I built Proxy429 after repeatedly hitting transient 429 throttling while using Claude Code with a GLM endpoint on Volcano Engine ARK. Reconnecting often let the work continue, which suggested a patient retrying proxy could make these failures less disruptive.

Proxy429 is also built with AI coding agents: I define the problems and evaluate the results as a daily user, while the agents help implement the code.

### Acknowledgments

- [cc-switch](https://github.com/farion1231/cc-switch) (MIT, © 2025 Jason Young). Parts of the Responses translation test suite are ported from its Rust tests; thinking-mode mapping follows cc-switch 3.20.0, and the `[cc-switch: omitted N bytes]` marker is kept for compatibility.

### Contributing

Issues and pull requests are welcome. When reporting a bug, include the stream ID shown in the console.

### License

[MIT](LICENSE) © 2026 aaahzb

---

## 中文

Proxy429 是一个面向 Claude Code、Codex CLI、Grok Build 及兼容 OpenAI/Anthropic API 客户端的本地 LLM API 代理。它能扛过上游的临时故障并自动重试，在 API 格式之间做路由与翻译，并在本地网页控制台中展示你的 Agent 与模型提供商之间的流量。

![Proxy429 状态页](docs/screenshot-status.jpg)

### 快速上手

1. **下载并运行**对应操作系统的版本。首次运行时，Proxy429 会自动生成配置文件。
2. **把客户端指向代理：**
   - Claude Code：`http://127.0.0.1:8080`
   - Codex CLI / Grok Build（Responses + Chat Completions API）：`http://127.0.0.1:8081`

   配置页可以根据当前配置生成 Codex、Grok Build 与 Claude Code 的设置命令。
3. **查看流量：** 打开 `http://127.0.0.1:8080/__logs`。

### 能做什么

- **自动重试。** 配置的状态码（429、5xx）按指数退避重试；HTTP 200 流内部的限流错误同样会重试。
- **贴合实际的路由。** 按模型名模式匹配、重命名，并为分类器、fast、多模态、搜索兜底等流量配置专用上游。
- **协议翻译。** OpenAI Responses 与 Chat Completions 请求可发往 Anthropic 上游，工具调用、思考和图片内容都完整保留。
- **可信的实时数字。** Token 与字节计数、缓存命中率、首 token 延迟、吞吐，以及 48 小时活跃度热图。
- **完整载荷检查。** 在途输出可按文本或原始 SSE 查看，完成的请求/响应可在 JSON 树中浏览并下载排查。
- **一键配置客户端：** Codex、Grok Build、Claude Code，中英双语控制台，支持 Windows 系统托盘、macOS 菜单栏运行，Linux 提供无界面网页控制台模式。

捕获到的载荷展示的是经过代理的内容；子代理之间的父子关系只有在请求本身带有该信息时才可见。

### 下载

| 平台 | Release 文件 |
|---|---|
| Windows x64 | `Proxy429-windows-x64.exe` |
| Linux x64 | `Proxy429-linux-x64.tar.gz` |
| macOS Apple Silicon（arm64） | `Proxy429-macOS-AppleSilicon-arm64.dmg` |

> [!WARNING]
> **macOS 首次启动：** Proxy429 使用 ad-hoc 签名，未做 Apple 公证，Gatekeeper 可能拦截。打开**系统设置 → 隐私与安全性**，找到 Proxy429 的提示并选择**仍要打开**；或执行 `xattr -d com.apple.quarantine /Applications/Proxy429.app`。更新替换应用后警告可能再次出现。Windows 版本因未签名也可能触发 SmartScreen。

### 截图

<details>
<summary><strong>流查看器。</strong> 实时流与完整载荷</summary>

![流查看器](docs/screenshot-stream.jpg)

</details>

<details>
<summary><strong>缓存命中。</strong> 各模型的命中率与缓存存活时间</summary>

![缓存命中明细](docs/screenshot-cache.jpg)

</details>

<details>
<summary><strong>请求日志。</strong> 路由、重试与耗时</summary>

![请求日志](docs/screenshot-logs.jpg)

</details>

<details>
<summary><strong>配置页面。</strong> 配置档与生成的设置命令</summary>

![配置页面](docs/screenshot-config.jpg)

</details>

### 文档

- [使用指南](docs/usage.md)——所有配置项与行为开关
- [设计与架构](docs/DESIGN.md)——翻译、路由与缓存的实现（英文）
- [Windows 快速上手](docs/windows-quickstart.md)
- [开机自启](docs/autostart-setup.md)

### 从源码构建

运行 `bash build.sh`（Windows PowerShell 也可运行 `powershell -ExecutionPolicy Bypass -File build.ps1`），产物输出到 `release/`。其他平台编译见[使用指南](docs/usage.md#rebuilding-for-other-platforms)。

### 项目缘起

我在火山引擎 ARK 的 GLM 端点上使用 Claude Code 时，经常遇到临时性的 429 限流。手动断开重连往往就能继续工作，这让我意识到：一个能够耐心重试的代理，可以减少这类故障对工作流的干扰。

Proxy429 本身也是借助 AI 编程 Agent 开发的：我负责定义问题，并以日常重度用户的身份验收结果，Agent 协助完成代码实现。

### 致谢

- [cc-switch](https://github.com/farion1231/cc-switch)（MIT，© 2025 Jason Young）：部分 Responses 翻译测试移植自其 Rust 测试；思考模式映射参考 cc-switch 3.20.0，并为兼容性保留 `[cc-switch: omitted N bytes]` 标记。

### 参与贡献

欢迎提交 Issue 和 Pull Request。报 bug 时附上控制台里的流 ID。

### 许可证

本项目采用 [MIT 许可证](LICENSE)，© 2026 aaahzb。
