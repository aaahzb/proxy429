//! Integration tests ported from `internal/translate/mid_conversation_developer_test.go`,
//! `internal/translate/none2low_test.go`, and `internal/translate/off2low_test.go`.

mod support;

#[path = "t_adaptive/mid_conversation_developer.rs"]
mod mid_conversation_developer;
#[path = "t_adaptive/none2low.rs"]
mod none2low;
#[path = "t_adaptive/off2low.rs"]
mod off2low;

use p429_translate::Map;
use serde_json::Value;

pub(crate) fn go_obj(v: Option<&Value>) -> Option<&Map> {
    v.and_then(Value::as_object)
}

pub(crate) fn go_arr(v: Option<&Value>) -> &[Value] {
    v.and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

pub(crate) fn go_str(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn go_i64(v: Option<&Value>) -> i64 {
    v.map(p429_jsonutil::to_int64).unwrap_or(0)
}

pub(crate) fn go_is_nil(m: &Map, key: &str) -> bool {
    m.get(key).map_or(true, Value::is_null)
}

pub(crate) fn obj_map(v: Value) -> Map {
    v.as_object().expect("JSON object").clone()
}

pub(crate) fn parse_obj(b: &[u8]) -> Map {
    serde_json::from_slice::<Map>(b).unwrap_or_else(|e| {
        panic!(
            "invalid JSON object: {e}; body={}",
            String::from_utf8_lossy(b)
        )
    })
}
