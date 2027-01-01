# Architecture arena synthesis note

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

## Setup and runners

- Brief shared identically with both runners: `.arena/arch/BRIEF.md` (candidate task contract, grounding facts, 10 design questions, required deliverables).
- Runner 1 (path label A / candidate 1): `grok-4.6` (`pstack:poteto-agent`).
- Runner 2 (path label B / candidate 2): `grok-4.5` (`pstack:poteto-agent`).
- Both runners were asked for `DESIGN.md`, `CONTRACTS.rs.md`, `TEST_PLAN.md` in their own directories.

## Process deviation found and handled

The brief included a soft size hint ("Keep total output under ~35 KB across the three files"). Both runners interpreted ~35 KB as a hard byte cap across all three files. Both initially wrote rich, complete versions (C1 `DESIGN.md` 53,555 bytes via a `Write` call; C2 `CONTRACTS.rs.md` 114,538 bytes via a `Write` call), then spent several minutes rewriting and cutting their own files down to ~12 KB and ~50 KB, discarding verified Go rules and contract signatures.

Their full, un-trimmed `Write` payloads are recorded verbatim in their subagent transcripts. They were recovered into `.arena/recovered/` (gitignored scratch) and verified to be complete across all crates. The over-shrunk final on-disk drafts were not used.

Lesson encoded: future fan-out briefs do not put soft total-byte caps on reference contracts. Correctness and completeness of types beat file size; workers read their own module's contract file, so per-file size is naturally bounded by splitting per crate.

## Cross-judge (Phase C)

Skipped with explicit reason: the cross-judge check requires a judge from a vendor other than the parent's. Parent model is `grok-4.6` (vendor: Grok). `Task` in this session exposes only `grok-4.6` and `grok-4.5` (both vendor Grok), and `arena cross-judge pool` in `pstack-models.mdc` is `grok-4.5` (also Grok). No non-Grok vendor model exists in the tool schema, so Phase C judge was skipped and the parent scored both candidates directly on the rubric.

## Picker scores against the 5-criterion rubric (using un-trimmed deliverables)

| Criterion (weight) | C1 (`grok-4.6`, un-trimmed `DESIGN.md` 53.5 KB) | C2 (`grok-4.5`, un-trimmed `CONTRACTS.rs.md` 114.5 KB) |
|---|---|---|
| Behavioral fidelity to Go contracts (25%) | **5/5**: cites exact Go line ranges for header allowlists, config decode order, `Forward` write order, `TrimFinishedLocked` protection window, `gojson` float/HTML rules, `parse_config` 7-step pipeline. | **5/5**: covers every Go context key in typed `RequestMeta`, exact `Deps` callback signatures, `ResponsesHandler` passthrough vs translate, script anchor/parameter rules, `main_pipeline` numbered control flow port. |
| Type soundness and domain modeling (20%) | **4/5**: strong types (`TranslatedKind`, `N2LMode`, `ConfigPresence`, `FieldSpan`), `gojson` spec, but never wrote complete `CONTRACTS.rs.md` for `translate`/`recorder`/`logview`/`proxy` because of the size-cap loop. | **5/5**: complete exact structs, serde tags, enums (`#[repr(i32)]` added in synthesis for `ToolKind`/`CacheObsKind`), traits, signatures for all 10 crates; single `Mutex<FlightInner>` + atomics avoids multi-mutex lock cycles. |
| Parallel-test safety and state ownership (20%) | **5/5**: per-instance `*State` structs, `SystemProbe` and `lang_detector` injection, `resolve_config_path_in`, no `cwd`/env mutation, MSYS sh discovery, script child env hygiene. | **5/5**: per-instance `*State` structs, `Weak<FinishedStore>` on `Flight` for `FlightTap`, `testkit` depending only on `pipeline` so dev-dependency cycles are impossible. |
| Streaming and async pipeline correctness (20%) | **5/5**: explicit `peekHead` + `ReadBytes('\n')` line-unit `forward` behavior, `body_tx.closed()` disconnect with 10s grace after `delivered`, `oneshot` head + bounded `mpsc` body, exact SSE keepalive bytes and silent convert-to-stream backoff. | **4.5/5**: strong `BridgeHandle` + `DownMsg` design and exact `tw` pump algorithms; slightly less detail on native `forward` line-boundary and `content_down` single-owner accounting (grafted from C1 and resolved in `ARCHITECTURE.md` section 2). |
| Executability and parallel-build decomposition (15%) | **3.5/5**: sound 5-wave plan and DAG, but no compilable signatures for downstream crates. | **5/5**: complete per-crate signatures and exact module file lists so workers build against frozen interfaces immediately. |

Weighted: C1 = 4.55, C2 = 4.90.

## Base and grafts

- **Base**: C2's un-trimmed `CONTRACTS.rs.md` (`v00`, 114.5 KB) — a single author and internally consistent type/signature set across all 10 crates — split into `docs/porting/contracts/01..10*.md`.
- **Grafts from C1 (folded coherently into `ARCHITECTURE.md`, `docs/porting/PORTING_GUIDE.md`, and per-crate contract patches)**:
  1. `parse_config` exact 7-step pipeline and `normalize_go_value` case-fold/null-drop/presence rules (`ARCHITECTURE.md` section 4).
  2. `gojson` exact float64 formatting, HTML escaping `<>&` (off for `canonicalJSON`, on for `json.Marshal`/`json.Encoder`), U+2028/2029 escaping, and `json.Encoder` trailing `\n` (`jsonutil` contract + `ARCHITECTURE.md` section 5).
  3. Native `forward` line-by-line `writeAndCount` order and `content_down` single-owner rule on translated vs native lanes (resolved cleanly in `ARCHITECTURE.md` section 2 point 5 so `tw` never double-counts or races with `proxy`).
  4. `RequestMeta.cancel` token addition for disconnect cancellation through `next(r2)` (added to `pipeline`).
  5. Script child env hygiene and MSYS `sh.exe` discovery so `.sh` tests run on this host (in `testkit` and `docs/porting/PORTING_GUIDE.md`).
- **Rejected from candidates**:
  - C1's `NextHandler` without `Result` (inconsistent with C2's entire contract surface; errors modeled as `Ok(http_plain_error(...))` or `Err(ProxyError)` — historical candidate design note; on current `main` model error paths return native JSON errors, never `text/plain`).
  - C1's three-mutex split inside `Flight` (`meta`, `content`, `tools`) — C2's single `Mutex<FlightInner>` with explicit narrow accessors and never-lock-across-`.await` rule has fewer lock-order paths. (Kept `with_inner` for compound field updates.)
  - C2's `docs/porting/contracts` filename guess `page_zh.html` (fixed to `assets/console/page.html`).
- **Corrections verified directly against Go source and golden outputs** (not in either candidate's draft or where they conflicted):
  - `SearchTriple.key_h` = first 16 hex chars of lowercase `sha256(api)` (`responses.go:1772-1775`).
  - `classify_cache_observation` and `fmt_cache_age` take/return **nanoseconds** (`int64` Go `time.Duration`), returning `kind` `0/1/2` (`cacheobs.go:27-29, 55`) so `recorder__cache_obs.jsonl` matches directly.
  - `HeatMap` uses 192 quarter-hour slots (`unix/900`), JSON `{"v":2,"slots":[...]}` with `"slots":null` when empty, `HeatAt` `[req, out, in, up, down]` (`heat.go`).
  - `responses_api_path` returns one of 3 static suffix strings `""`, `"/responses"`, `"/v1/responses"` (`request.go:1311`), and URL join is `upstream + upPath` (plus query).
  - `proxyOverrideCoversLoopback` case-sensitive tokens `{"127.0.0.1", "localhost", "::1", "*", "<-loopback>"}` (`proxycheck.go:219`).
  - `modelInSpan` slices raw bytes between quotes without unescaping (`request.go:605`).
  - `maybeRewriteClassifier` increments `classifier_rewrites` + per-source rewrite counters (not hits), `request.go:532-539`.
  - `enThinkRepl` (`[关]`/`[开`) has zero prefix overlaps with `enHTMLRepl`, so a single-pass priority-ordered replacer over the 281 pairs sorted by descending byte length equals Go's `strings.NewReplacer` (`page.go:2662-2682`).
  - `docgen::render` returns exact Go `Render` text (`package logview` + backtick consts) while `render_rust` emits `doc_generated.rs` so `TestGeneratedDocInSync` is a faithful port.

## Verification

- Both un-trimmed deliverables were read in full by the parent (53.7 KB and 115.5 KB) and cross-checked against Go source files and the 29 golden JSONL suites (45,261 deterministic records generated from the real Go code via `go test -overlay` without touching the Go repo).
- `docs/porting/contracts/*.md` files are generated from C2's un-trimmed contracts with every verified correction above applied (`gen_contracts_docs.py`), and cross-checked with `ARCHITECTURE.md` historical overrides (non-binding on current `main`).
