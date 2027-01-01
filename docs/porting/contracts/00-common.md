# Proxy429 Rust contracts: common conventions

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

Historical note: these files were the synthesized cross-crate Rust API contracts during the 2026-12 port. On current `main` they are NON-BINDING reference snapshots. Where any statement here conflicts with `CLAUDE.md` (§1 downstream-invisibility red line and narrow-contract exceptions), `AGENTS.md`, `docs/DESIGN.md`, `docs/usage.md`, or current code and tests under `crates/*/src` and `crates/*/tests`, those current sources ALWAYS win over anything in `docs/porting/`.

Conventions used in code blocks:
- (Historical porting convention only — `crates/*/src` on `main` is ALREADY implemented; NEVER replace working Rust bodies with `unimplemented!()`): `pub fn foo(...) -> T { unimplemented!() }` or `pub fn foo(...);` in these spec blocks meant "implement the function body".
- `unimplemented!()` appears only inside function bodies in specs; your delivered crate must have zero `unimplemented!()` or `todo!()` left in non-test code.
- Common type aliases used across all blocks (import or define locally in the module):
  `use std::sync::Arc; use std::pin::Pin; use parking_lot::{Mutex, RwLock}; use bytes::Bytes; use http::{HeaderMap, Method, StatusCode, Uri};`
  `type Map = serde_json::Map<String, serde_json::Value>; type V = serde_json::Value;`
  `type ByteStream = Pin<Box<dyn futures::Stream<Item = Result<Bytes, std::io::Error>> + Send>>;` (the canonical `ByteStream` lives in `p429_pipeline::ByteStream`).
- Zero mutable `static` globals in production code across all library crates. Only immutable `std::sync::LazyLock` tables/regexes.
- Never enable `serde_json` `preserve_order` anywhere in the workspace. `serde_json::Map` must be a `BTreeMap` (sorted keys, matching Go `encoding/json`).
- Cross-crate canonical types come from `p429_pipeline` (`Pipeline` crate `crates/pipeline/src/lib.rs`): `NextHandler`, `SharedFut`, `ProxyRequest`, `RequestMeta`, `ProxyResponse`, `ResponseControl`, `RespCtrlState`, `SearchGuardCfg`, `WriterKind`, `ByteSink`, `BufferSink`, `DownMsg`, `BridgeHandle`, `bridge`, `FlightTap`, `SearchTriple`, `SearchReplayCtx`, `TranslatedKind`, `N2LMode`, `N2L_NONE`, `N2L_STEALTH`, `N2L_TRY_ON`, `ProxyError`, `ByteStream`, `http_plain_error`, `write_responses_error`, `write_chat_error`, `query_first`. Do not redeclare them in another crate.

