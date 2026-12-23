# Proxy429 Rust contracts: common conventions

These files are the synthesized cross-crate Rust API contracts. Read `ARCHITECTURE.md` in the workspace root alongside your crate's contract file: where an inline note in these contracts conflicts with `ARCHITECTURE.md` ("Binding contract rules") or with compiled code in `crates/pipeline/src/lib.rs` and `crates/testkit/src/lib.rs`, those two win.

Conventions used in code blocks:
- `pub fn foo(...) -> T { unimplemented!() }` or `pub fn foo(...);` outside a trait means implement the function body.
- `unimplemented!()` appears only inside function bodies in specs; your delivered crate must have zero `unimplemented!()` or `todo!()` left in non-test code.
- Common type aliases used across all blocks (import or define locally in the module):
  `use std::sync::Arc; use std::pin::Pin; use parking_lot::{Mutex, RwLock}; use bytes::Bytes; use http::{HeaderMap, Method, StatusCode, Uri};`
  `type Map = serde_json::Map<String, serde_json::Value>; type V = serde_json::Value;`
  `type ByteStream = Pin<Box<dyn futures::Stream<Item = Result<Bytes, std::io::Error>> + Send>>;` (the canonical `ByteStream` lives in `p429_pipeline::ByteStream`).
- Zero mutable `static` globals in production code across all library crates. Only immutable `std::sync::LazyLock` tables/regexes.
- Never enable `serde_json` `preserve_order` anywhere in the workspace. `serde_json::Map` must be a `BTreeMap` (sorted keys, matching Go `encoding/json`).
- Cross-crate canonical types come from `p429_pipeline` (`Pipeline` crate `crates/pipeline/src/lib.rs`): `NextHandler`, `SharedFut`, `ProxyRequest`, `RequestMeta`, `ProxyResponse`, `ResponseControl`, `RespCtrlState`, `SearchGuardCfg`, `WriterKind`, `ByteSink`, `BufferSink`, `DownMsg`, `BridgeHandle`, `bridge`, `FlightTap`, `SearchTriple`, `SearchReplayCtx`, `TranslatedKind`, `N2LMode`, `N2L_NONE`, `N2L_STEALTH`, `N2L_TRY_ON`, `ProxyError`, `ByteStream`, `http_plain_error`, `write_responses_error`, `write_chat_error`, `query_first`. Do not redeclare them in another crate.

