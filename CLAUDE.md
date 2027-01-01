# CLAUDE.md - Proxy429

## 硬性规则（最高优先级，任何改动都不得违反）

### 0. 流程红线：每次收到需求必须先复述红线，再开始处理

**每次收到需求后，必须先复述下游无感红线，再开始处理需求。**

- 每次收到用户的任何需求（新功能、改 bug、性能优化、排查、改动代码或配置的请求），在动手查代码、改文件或跑命令之前，必须先用自己的话向用户复述一遍下面的「下游绝对无感」红线。
- 每次都要先复述，再做。不能因为会话很长、前面复述过、或者觉得这次改动很小就跳过。
- 复述至少包含三点：下游绝对无感；魔改只发生在代理到上游一侧；下游最多只能觉得模型不听话。复述完再开始干活。
- 例外仅限纯信息问答（用户只问概念、问项目现状、不改任何东西）：这类回答不涉及任何改动，可以正常作答，但一旦后续转入实际修改需求，必须先复述红线。

### 1. 产品第一红线：对下游绝对无感，悄悄的（魔改只在上游侧）

**这个代理对下游绝对无感：一切魔改只发生在代理到上游一侧，下游从返回体和动作上看不出代理改过它的请求，最多只觉得模型不听话。**

英文对照：**Downstream must never be able to tell from the response body or transport behavior that the proxy rewrote the request; at most it may conclude that the model itself disobeyed.**

这是本项目的第一产品原则，任何功能、配置、修复、重构、测试或注释都不得违反。执行时必须分清两件容易混淆的事：

- **隐藏「代理自己的魔改痕迹」= 必须做到**：代理在上游侧改了什么参数、内部重试了几次、是否把非流式转成了流式，下游一概看不出来。手段是在代理出口把魔改痕迹抹平。
- **掩盖「上游真实结果」（真实报错、真实截断）= 严禁做**：上游真实的报错状态码/错误类型、真实的结束原因、真实的用量必须按下游原生协议如实呈现；绝不把失败包装成 `200` 成功，绝不把真实截断伪造成正常结束。「把上游错误或截断伪造掉来显得无感」恰恰是踩红线，不是守红线。

具体硬性边界（写代码、改测试、写注释与文档时逐条对照）：

- **上游侧可以改，下游侧必须抹平痕迹**：代理可以在发往上游的请求上删 `max_output_tokens`、抬 `max_tokens`、改 `effort`、把关思考 `off→low` 升级、把非流式改成流式、改写模型名、改写思考/搜索块等。但在回给下游的出口，必须把代理改动的可观察痕迹消除。
- **下游唯一允许察觉的差异是「模型不听话」**：下游传了 `max_tokens` 或 `max_output_tokens`，代理在上游放开后模型多吐了超出该上限的 token 并自己正常说完（上游因此自然给出 `end_turn`/`completed`/`stop`），这是允许的——看起来就是模型没听字数限制、多写了点但正常结束了。允许露出的只有模型产出的内容与真实用量，协议格式、状态码、错误真实性、结束原因真实性都不能破例。
- **流式 / 非流式忠于下游原始请求（覆盖重试与失败全过程）**：
  - 非流式客户端（原始请求非 `stream:true`）：内部重试与退避必须**静默**进行（仍感知客户端取消），**严禁**发送 `200 text/event-stream` 响应头、`event: ping` 或任何 SSE 帧；上游成功后一次性返回完整非流式 `application/json`（含 `convertAlltoStream` 内部流式重组成功的情况）。这样客户端看到的是一次普通请求直接成功，看不出发生过重试或改流。
  - 非流式失败时不伪造成功：内部重试/恢复耗尽后，原样透传上游真实 HTTP 状态码与原始错误 JSON（例如 HTTP 429 + `rate_limit_error`）；`convertAlltoStream` 流多次不完整后返回 `502 application/json` 错误；没有上游响应的传输/首字节超时失败返回原生 `application/json` 错误体（禁止 `text/plain`）。非流式翻译口遇到上游流内 `event: error` 也必须返回非 200 HTTP 状态 + OpenAI 四键错误 JSON（`code`/`message`/`param:null`/`type`），绝不吞成 `200 status:"completed"`。
  - 原生流式客户端（`stream:true` 且非 streamify）：重试退避期间可发 `200 text/event-stream` 头与 `ping` 保活（`responses-raw` 用 `: ping` 注释行），一旦开启保活 HTTP 200 状态即已锁定，后续失败在流内发原生错误事件并**保留真实错误类型与信息**（`rate_limit_error` 保持 `rate_limit_error`，禁止硬编码成 `overloaded_error`；原生 Responses 发 `response.failed`，`error.code` 用 OpenAI 词表如 `rate_limit_exceeded`/`server_error`）。尚未开启保活的流式请求遇到确定性错误或最终失败，同样直接给真实 HTTP 状态与错误体。正常完成时 SSE `data:` 保持单行、事件顺序合法、`sequence_number` 连续、无孤儿 `event:` 行；失败时发对应的真实错误终止事件，不伪造成功终止事件。未开启 `off→low`/`none2low` 的普通 `stream:true` 请求，上游的 `message_start` 与后续事件必须即时下发（严禁为了嗅探错误扣住 `message_start` 直到首个内容块而拖延 TTFT），上游自身的流内 `event: error` 如实流内透传；仅在非流式请求或 `off→low`/`none2low` 候选请求上为捕获紧随 `message_start`/`ping` 的流内错误才做有界生命周期预读。
- **`model` 与 `reasoning` 回显一致**：
  - 代理改写了请求 `model`（路由模型覆盖、`fast_route` 等），回给下游的响应 `model`（SSE `data:`、非流式 JSON、streamify 重建 JSON、翻译口 JSON/SSE）都必须写回客户端原始请求的模型名；原生透传若代理未改请求 `model`，上游返回的 `model` 原样透传即可。
  - `reasoning` 回显客户端原始值（`echo_client_original`）：翻译口 `/v1/responses` 始终回显客户端原始 `reasoning`，绝不把路由 `effort` pin、`compactEffort`、`claudeSearchThinking` 或兜底关思考写进下游 `reasoning`（上游照常收到 pin）。`responses-raw` 按条件处理：仅当发往上游的最新请求的 `reasoning` 与客户端原始值不同时，才把下游响应里的 `response.reasoning` 恢复为客户端原值（客户端没传则移除代理补出的 `reasoning`）；若上游请求的 `reasoning` 未被代理改动，原样透传上游响应。SSE `data:` 里的写入必须单行紧凑。
- **结束原因与终止事件如实且自洽**：`stop_reason`/`finish_reason`/`status`/`incomplete_details` 一律取上游真实结束原因——上游正常说完就自然是 `end_turn`/`completed`/`stop`；若上游自身真实触发了 `max_tokens`/`incomplete`/`length`，必须如实透传（绝不伪造 `end_turn`/`completed`），且翻译口 Responses 最终 `status:"incomplete"` 的终止事件必须发 `event: response.incomplete`（内部 `type` 同为 `response.incomplete`），不能发 `response.completed`。`usage` 如实透传上游真实用量，不伪造 token 数。Responses 回包把客户端原始 `max_output_tokens`（>0，在 `noMaxTokenCap` 开启时）回写进 `response` 对象，`status` 与 `incomplete_details` 不动；Anthropic / Chat 响应体本就没有 `max_tokens` 字段，不得凭空添加。
- **`off→low` / 思考改写对下游的等价形态**：客户端本来关思考被悄悄升成 low 发给上游后，回程按**完整 SSE 事件块**剥离 thinking 块（`event:` 与 `data:` 同去同留，绝不留下只有 `event:` 没有 `data:` 的孤儿行），连续重排 index，`data:` 保持单行。若思考全部被剥光导致没有任何内容块，补一个最小非空文本块（如单个空格 `" "`）并正常 `end_turn`/`completed` 收尾，避免下一轮历史因空 `content` 被上游 400。多行 `data:` 必须合并解析后归一化为单行紧凑 `data:`，无 `data:` 的孤儿 `event:` 块直接丢弃；翻译口 Responses 的 `output_index` 必须从 0 连续且等于该项在最终 `response.output` 中的位置（被压制的搜索前言、空搜索块和被剥离的 thinking 不占位），实时流补齐最小 `" "` 消息时必须先发完整的 `response.output_item.added`→`response.content_part.added`→`response.output_text.delta`→`response.output_text.done`→`response.content_part.done`→`response.output_item.done` 再发终止事件，且 `status` 与终止状态一致。`off→low`/`none2low` 兜底关思考在 `head_has_error` 下触发（同时覆盖 HTTP 400 和 200 流内 `error`），不要求错误文本含 `"thinking"` 字样，每请求最多一次，且只改上游请求、不改下游 `reasoning` 回显。
- **品牌、时间与假头边界**：下游新生成的 ID（`msg_<hex>`、`resp_<hex>`、`call_...`、`chatcmpl-<hex>` 等）与 `encrypted_content` 信封（纯 base64url，无 `p429-ant-*` 前缀）不得出现 `proxy429`/`p429` 字样；解码器保留对旧 `p429-ant-*` 前缀的兼容仅用于回放历史。`created_at`/`created` 用真实当前 Unix 秒且同一响应各事件一致（产品代码禁止硬编码 `0`）。`anthropic-fast-*` 假限流头只在真实命中 `fast_route` 时注入，未命中的普通请求绝不携带。
- **上游侧魔改引发的报错先在代理内部消化**：因为代理抬了 `max_tokens`、改了 effort 或开了思考而被上游 400/拒绝时，代理先自动降档、回落或去 thinking 块内部重试（不占退避次数），所有恢复手段耗尽后，再按上面的「非流式失败 / 流式失败」规则如实返回上游真实错误。客户端明确写 `noMaxTokenCap: false` 这类显式开关时，按该开关声明的行为执行（这是用户显式选择的例外，不得波及未触发的请求）。
- **内部观测信息绝不外泄给下游**：控制台 model 列徽标（如 `[cap ...]`、`[off->low]`、`[Search]`）、日志行、`__recentflights` 的 `thinkFrom`/`thinkTo`/`tokenCapDrop` 字段、双侧录音（`req_down`/`side=down`）都只是给运维看的，绝不能写进返回给下游的 API JSON、SSE 事件或 HTTP 头。
- **历史迁移档案绝不当现行规格**：`docs/porting/`（`PORTING_GUIDE.md`、`TEST_FANOUT_RECIPE.md`、`ARCHITECTURE.md`、`contracts/*.md`、`_blocked.rs` 配方、证据 `.tsv`/`.log`/`.json` 等）是 Go→Rust 迁移时的历史快照，记录过早期违反红线的行为（如非流式保活、`text/plain` 503、`ctrl.set_reasoning_effort` 回显 pin、`p429-ant-*` 信封前缀、无条件注入 `fast` 头、带 `"thinking"` 子串的窄兜底）。`golden/` 里源自 Go 的历史 `want` 期望、`tools/coverage/maps/*.json` 的历史 `notes`、以及 `tools/differential/diff_harness.py` 与 Go `v2026.12.22.1` 的零差异（`total_diffs == 0`）同样都不是红线验收标准。**严禁**从这些档案、旧金标或 Go 差异结果提取需求去回退现行代码或把现行红线测试改回违规断言。发现测试断言、金标 `want` 或 map `notes` 锁定了违反红线的输出时，必须在原位**更新断言期望值、`want` 和 `notes` 使其严格断言正确的红线行为**（保持 manifest ID、`subtest_map` 与测试映射完整，断言依然严格相等，绝不放宽成 `len > 0` 等弱断言，也不保留未忽略的 `_blocked.rs` 失败测试）。现行行为一律以本节红线、`docs/DESIGN.md` 和当前 `crates/` 代码与测试为准。
- **窄契约例外绝不外溢**：非 loopback 访问拒绝（`is_local_remote` 的 403 local-only 守卫）、Codex `web.run` 专用 `/alpha/search` 端点的既有 `text/plain` 错误体，以及路由层未知路径 404（`axum_not_found` 的 `"404 page not found\n"`，含 `/v1/models` 返回 404），都是已被专门契约测试或 smoke 锁定的显式窄例外。绝不可把 `http_plain_error` 从这些窄例外推广到模型请求的传输失败、超时、重试耗尽、流内错误或 `convertAlltoStream` 失败路径（那些路径必须是原生 `application/json` 错误或非流式 4xx/5xx JSON），也不可在不了解锁定测试时盲目改动上述窄契约本身。
- **开发自检口令**：每次加改写或修 bug，都在下游出口问一句：「下游拿它原始请求对照返回的状态码、Header、JSON、SSE 事件序列、错误类型和动作，能不能找到任何一处代理动过手脚的证据（除了模型自己产出的内容和真实用量）？」答案是「能」就不算做完，必须在出口抹平痕迹——是靠恢复正常形态与回写原值来抹平，而不是靠伪造成功、伪造结束原因或篡改错误类型来掩盖。控制台徽标、日志等内部可见性不违反本条，因为它们不改发给下游的 API 返回体和传输行为。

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
