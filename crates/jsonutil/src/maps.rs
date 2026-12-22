use serde_json::{Map, Value};

pub type JsonMap = Map<String, Value>;

pub fn as_obj(v: &Value) -> Option<&JsonMap> {
    v.as_object()
}

pub fn as_arr(v: &Value) -> Option<&Vec<Value>> {
    v.as_array()
}

pub fn as_str(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

pub fn obj_str<'a>(m: Option<&'a JsonMap>, k: &str) -> &'a str {
    match m {
        Some(m) => m.get(k).map(as_str).unwrap_or(""),
        None => "",
    }
}

pub fn parse_obj_map(bytes: &[u8]) -> Option<JsonMap> {
    match crate::codec::from_slice(bytes).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}
