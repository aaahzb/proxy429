## 2. `p429-jsonutil` (`crates/jsonutil/src/lib.rs`) — depends on `serde`, `serde_json` (features `arbitrary_precision`, NOT `preserve_order` -> `Map` is BTreeMap = Go sorted map keys)

```rust
pub type JsonMap = serde_json::Map<String, serde_json::Value>;
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FieldSpan {
    #[serde(rename = "Name")] pub name: String,
    #[serde(rename = "KeyStart")] pub key_start: usize,
    #[serde(rename = "KeyEnd")] pub key_end: usize,
    #[serde(rename = "ValStart")] pub val_start: usize,
    #[serde(rename = "ValEnd")] pub val_end: usize,
}
pub fn to_int64(v: &serde_json::Value) -> i64 { unimplemented!() } // as_f64 -> trunc toward zero (`n as i64`), else 0
pub fn locate_top_fields(body: &[u8]) -> Option<Vec<FieldSpan>> { unimplemented!() } // None on non-object/invalid value; exact key span via Go findKeySpan literal rule
pub fn set_top_level_json_value(body: &[u8], key: &str, raw_value: Option<&[u8]>) -> Option<Vec<u8>> { unimplemented!() } // None raw deletes; missing+None returns Some(copy unchanged); preserves indent/CRLF/order
pub fn as_obj(v: &serde_json::Value) -> Option<&JsonMap> { unimplemented!() }
pub fn as_arr(v: &serde_json::Value) -> Option<&Vec<serde_json::Value>> { unimplemented!() }
pub fn as_str(v: &serde_json::Value) -> &str { unimplemented!() } // "" when non-string
pub fn obj_str<'a>(m: Option<&'a JsonMap>, k: &str) -> &'a str { unimplemented!() } // "" when missing
pub fn parse_obj_map(bytes: &[u8]) -> Option<JsonMap> { unimplemented!() } // serde_json Value object only; float numbers read via as_f64
pub fn to_go_vec(v: &serde_json::Value, escape_html: bool) -> Vec<u8> { unimplemented!() } // Go encoding/json marshal of float64-valued `interface{}`: BTreeMap sorted keys, Go float64 format (1.0->1, 1e3->1000, 1e21->1e+21, 1e-7->1e-7; use ryu via serde_json::to_string(&num) formatting rule described in ARCHITECTURE.md), escapes < > & U+2028 U+2029 iff escape_html
pub fn to_go_json_vec(v: &serde_json::Value) -> Vec<u8> { to_go_vec(v, true) } // Go json.Marshal
pub fn to_go_line(v: &serde_json::Value) -> Vec<u8> { unimplemented!() } // Go json.Encoder.Encode: to_go_vec(v, true) + b'\n'
pub fn from_slice(bytes: &[u8]) -> Result<serde_json::Value, serde_json::Error> { unimplemented!() } // full JSON value, unbounded depth via Deserializer.disable_recursion_limit() + .end(), numbers as normal serde_json Number
pub fn parse_go_value(bytes: &[u8]) -> Option<serde_json::Value> { unimplemented!() } // from_slice ok -> recursively convert every JSON number to f64 Number::from_f64(n.as_f64()) (Go map[string]interface{} float64 semantics); non-finite -> None
pub fn go_json_quote(s: &str) -> Vec<u8> { unimplemented!() } // Go json.Marshal(string) bytes (HTML-safe escaping)
pub fn compact_json(raw: &[u8]) -> Result<Vec<u8>, serde_json::Error> { unimplemented!() } // json.Compact equivalent: keeps key order, escapes, string bytes verbatim
```



## Golden tests required (`crates/jsonutil/tests/`)

Read `docs/PORTING_GUIDE.md` for base64/golden conventions. Files at workspace root `golden/`:
- `jsonutil__locate_top_fields.jsonl` (`in_b64`, `want.{ok, spans}` — compare `serde_json::to_value(spans_or_empty_array)` directly with `want["spans"]` and `ok` boolean).
- `jsonutil__set_top_level.jsonl` (`in_b64`, `key`, `has_raw`, `raw_label` in `nil_delete`/`null`/`str`/`obj`/`bool` -> raw bytes `b"null"`, `b""val-x""`, `b"{\"type\":\"disabled\"}"` or `b"{"type":"disabled"}"` — read the exact mapping from `tools/golden/src/jsonutil_golden_test.go` lines 73-82: `str` is `"val-x"`, `obj` is `{"type":"disabled"}`, `bool` is `true`, `null` is `null`, `nil_delete` has `has_raw=false` -> `raw_value=None`; compare returned `out_b64` and `ok` byte-exact against `want`). **Important**: read `tools/golden/src/jsonutil_golden_test.go` to get exact `rvs` bytes.
- `jsonutil__helpers.jsonl` (`v_json` + `go_typed`/`json_decoded` -> verify `to_int64`, `as_obj`, `as_arr`, `as_str` on `v_json`; note Go `as_str` returns `""` for non-string, `as_obj`/`as_arr` return nil (`null` in JSON) for non-matching type).

Also port both Go tests from `tools/coverage/go_test_sources.json` (`internal/jsonutil` package: `json.go` helpers `maps.go` tests — 2 top-level tests with their subtests) and write fragment `tools/coverage/maps/jsonutil.json` covering all `internal/jsonutil::*` test ids plus any `config-key` ids assigned by your brief (none beyond `internal/jsonutil` test ids).
